// AR Sandbox TC: the window and the frame loop.
// Copyright (C) 2026 the AR Sandbox TC authors. Based on Sandbox.cpp of the AR Sandbox by Oliver Kreylos.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use crate::boxlayout::BoxLayout;
use crate::colormap::ColorMap;
use crate::depth::{file::DepthFile, file::FileSource, DepthSource, Intrinsics};
use crate::filter::{FilterSettings, FilterThread, FrameFilter};
use crate::geom::{self, Mat4, Vec3};
use crate::gl::glow;
use crate::picture::Picture;
use crate::terrain::Terrain;
use crate::water::{self, Adders, Rain, Water, WaterSettings};
use crate::{dump, log};
use glow::HasContext;
use glutin::config::{ConfigTemplateBuilder, GlConfig};
use glutin::context::{ContextApi, ContextAttributesBuilder, GlProfile, NotCurrentGlContext, PossiblyCurrentContext, Version};
use glutin::display::{GetGlDisplay, GlDisplay};
use glutin::surface::{GlSurface, Surface, SwapInterval, WindowSurface};
use glutin_winit::{DisplayBuilder, GlWindow};
use raw_window_handle::HasWindowHandle;
use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::time::Instant;
use winit::application::ApplicationHandler;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Fullscreen, Window, WindowId};

/// Where depth frames come from.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    File(String),
}

/// How the program was started (command line), after the settings file.
#[derive(Clone, Debug, Default)]
pub struct Options {
    pub source: Option<Source>,
    pub box_layout: Option<PathBuf>,
    pub projector_matrix: Option<PathBuf>,
    pub window: Option<(u32, u32)>,
    pub display: Option<String>,
    pub frames: Option<u64>,
    pub fixed_step: Option<f64>,
    pub script: Option<PathBuf>,
    pub screenshots: Vec<(u64, PathBuf)>,
    pub shaders: PathBuf,
    pub etc: PathBuf,
}

/// The surface settings of this version (today's names and defaults, `Sandbox.cpp` RenderSettings).
#[derive(Clone, Debug)]
pub struct Look {
    pub use_contour_lines: bool,
    pub contour_line_spacing: f32,
    pub color_map: String,
    pub water_opacity: f32,
    pub elevation_range: (f64, f64),
}

impl Default for Look {
    fn default() -> Look {
        Look { use_contour_lines: true, contour_line_spacing: 2.0, color_map: "HeightColorMap.cpt".into(), water_opacity: 2.0, elevation_range: (-1000.0, 1000.0) }
    }
}

/// Reads `ProjectorMatrix.dat`: 16 little-endian doubles, row by row.
pub fn read_projector_matrix(path: &Path) -> Result<Mat4, String> {
    let b = std::fs::read(path).map_err(|e| format!("Cannot read the projector matrix {}: {e}", path.display()))?;
    if b.len() != 128 {
        return Err(format!("The projector matrix {} has {} bytes; it should have 128.", path.display(), b.len()));
    }
    let mut m = [[0.0; 4]; 4];
    for (k, c) in b.chunks(8).enumerate() {
        m[k / 4][k % 4] = f64::from_le_bytes(c.try_into().unwrap());
    }
    Ok(m)
}

/// The box seen from straight above, filling a window of the given aspect (width / height): for a sandbox
/// without projector calibration. Higher sand is nearer.
pub fn top_down_view(layout: &BoxLayout, elevation: (f64, f64), aspect: f64) -> Mat4 {
    let c = &layout.corners;
    let n = layout.base_plane.normal;
    let z = geom::scale(n, 1.0 / geom::mag(n));
    let xd = geom::add(geom::sub(c[1], c[0]), geom::sub(c[3], c[2]));
    let x = geom::sub(xd, geom::scale(z, geom::dot(xd, z)));
    let x = geom::scale(x, 1.0 / geom::mag(x));
    let y = geom::cross(z, x);
    let center = geom::mid(geom::mid(c[0], c[1]), geom::mid(c[2], c[3]));
    let (mut hx, mut hy) = (0.0f64, 0.0f64);
    for p in c {
        let d = geom::sub(*p, center);
        hx = hx.max(geom::dot(d, x).abs());
        hy = hy.max(geom::dot(d, y).abs());
    }
    if hx / hy > aspect {
        hy = hx / aspect;
    } else {
        hx = hy * aspect;
    }
    let (emin, emax) = elevation;
    let (ez, ec) = (2.0 / (emax - emin), (emax + emin) / 2.0);
    let off = layout.base_plane.offset / geom::mag(n);
    let row = |v: Vec3, s: f64, shift: f64| [v[0] * s, v[1] * s, v[2] * s, shift];
    [
        row(x, 1.0 / hx, -geom::dot(center, x) / hx),
        row(y, 1.0 / hy, -geom::dot(center, y) / hy),
        row(z, -ez, (off + ec) * ez),
        [0.0, 0.0, 0.0, 1.0],
    ]
}

enum Feed {
    /// One depth frame read and filtered per drawn frame (`--fixed-step` with a recorded stream).
    Lockstep { file: DepthFile, filter: Box<FrameFilter> },
    Live { filter: FilterThread, source: Box<dyn DepthSource> },
}

struct Sandbox {
    gl: glow::Context,
    terrain: Terrain,
    look: Look,
    layout: BoxLayout,
    color_maps: Vec<String>,
    color_map_index: usize,
    projection: Mat4,
    viewport: (usize, usize),
    feed: Feed,
    depth_size: (usize, usize),
    last_depth: Vec<f32>,
    frame: u64,
    started: Instant,
    script: BTreeMap<u64, Vec<String>>,
    screenshots: Vec<(u64, PathBuf)>,
    frames: Option<u64>,
    fixed_step: Option<f64>,
    etc: PathBuf,
    pending_dumps: Vec<(String, PathBuf)>,
    /// `None` when `waterSpeed` was 0 or less at start, as in the C++ program.
    water: Option<Water>,
    water_settings: WaterSettings,
    /// The full-area water source in cm/s (`addWater`); only commands change it.
    global_water_rate: f32,
    /// The amounts the 1 and 2 keys added to the water deposit when pressed, taken back on release.
    deposit_keys: [Option<f32>; 2],
    /// R (rain) and F (dry) held.
    rain_keys: [bool; 2],
    /// The mouse pointer in window pixels, top row 0.
    pointer: Option<(f64, f64)>,
    /// The ranges the C++ water dialog's sliders hold `snowLine` and `snowMelt` to.
    snow_line_range: (f64, f64),
    snow_melt_max: f64,
    sand_changed: bool,
    last_frame: Option<Instant>,
}

fn load_script(path: &Path) -> Result<BTreeMap<u64, Vec<String>>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("Cannot read the script {}: {e}", path.display()))?;
    let mut script: BTreeMap<u64, Vec<String>> = BTreeMap::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let (frame, cmd) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        match frame.parse::<u64>() {
            Ok(f) if f >= 1 && !cmd.trim().is_empty() => script.entry(f).or_default().push(cmd.trim().to_string()),
            _ => return Err(format!("{} line {}: expected <frame index from 1> <command...>", path.display(), n + 1)),
        }
    }
    Ok(script)
}

impl Sandbox {
    fn new(gl: glow::Context, opts: &Options, viewport: (usize, usize)) -> Result<Sandbox, String> {
        let look = Look::default();
        let layout_path = opts.box_layout.clone().ok_or("No box layout: run the set-up first (arsandbox-tc --setup).")?;
        let layout = BoxLayout::read(&layout_path).map_err(|e| format!("Cannot read the box layout {}: {e}", layout_path.display()))?;
        let map = ColorMap::load(&opts.etc.join(&look.color_map))?;
        // The valid elevations are those the colour map covers (Sandbox.cpp intersects the two ranges).
        let elevation = (look.elevation_range.0.max(map.min), look.elevation_range.1.min(map.max));
        let lockstep = opts.fixed_step.is_some();
        let (feed, intrinsics, depth_size): (Feed, Intrinsics, (usize, usize)) = match &opts.source {
            Some(Source::File(prefix)) => {
                let mut src = FileSource::open(prefix).map_err(|e| format!("Cannot play the recording: {e}"))?;
                let size = src.size();
                let intrinsics = src.intrinsics();
                let correction = src.pixel_correction().unwrap_or_default();
                let filter = FrameFilter::for_sandbox(size.0, size.1, &FilterSettings::default(), correction, &intrinsics.depth_projection, &layout.base_plane, elevation);
                let feed = if lockstep {
                    Feed::Lockstep { file: src.take_reader().expect("fresh source"), filter: Box::new(filter) }
                } else {
                    let thread = FilterThread::start(filter);
                    src.start(Box::new(thread.sink()));
                    log::info(&format!("Depth source: {}", src.describe()));
                    Feed::Live { filter: thread, source: Box::new(src) }
                };
                (feed, intrinsics, size)
            }
            None => return Err("No depth source given (--source file:<prefix>).".into()),
        };
        if !intrinsics.depth_lens_distortion.is_identity() {
            // shortcut: lens distortion is not corrected; Kinect v1 and the synthetic and recorded test streams carry none.
            log::warn("The camera reports lens distortion; this version does not correct it.");
        }
        let mut terrain = Terrain::new(&gl, &opts.shaders, depth_size, intrinsics.depth_projection, &layout.base_plane)?;
        terrain.set_color_map(&gl, &map, &layout.base_plane);
        let water_settings = WaterSettings::default();
        let water = if water_settings.water_speed > 0.0 { Some(Water::new(&gl, &opts.shaders, &water_settings, &layout, elevation)?) } else { None };
        let snow_melt_max = 10f64.powf((water_settings.snow_melt as f32 as f64).log10().ceil() + 1.0);
        let projection = match &opts.projector_matrix {
            Some(p) => read_projector_matrix(p)?,
            None => {
                log::warn("No projector calibration: showing the box from above. Run the set-up to line the picture up with the sand.");
                top_down_view(&layout, elevation, viewport.0 as f64 / viewport.1 as f64)
            }
        };
        let script = match &opts.script {
            Some(p) => load_script(p)?,
            None => BTreeMap::new(),
        };
        let mut color_maps: Vec<String> = std::fs::read_dir(&opts.etc)
            .map(|d| d.filter_map(|e| e.ok()?.file_name().into_string().ok()).filter(|n| n.to_ascii_lowercase().ends_with(".cpt")).collect())
            .unwrap_or_default();
        color_maps.sort();
        let color_map_index = color_maps.iter().position(|n| *n == look.color_map).unwrap_or(0);
        unsafe {
            gl.enable(glow::DEPTH_TEST);
            gl.depth_func(glow::LEQUAL);
            gl.clear_color(0.0, 0.0, 0.0, 1.0);
        }
        Ok(Sandbox {
            gl,
            terrain,
            look,
            layout,
            color_maps,
            color_map_index,
            projection,
            viewport,
            feed,
            depth_size,
            last_depth: vec![0.0; depth_size.0 * depth_size.1],
            frame: 0,
            started: Instant::now(),
            script,
            screenshots: opts.screenshots.clone(),
            frames: opts.frames,
            fixed_step: opts.fixed_step,
            etc: opts.etc.clone(),
            pending_dumps: Vec::new(),
            water,
            water_settings,
            global_water_rate: 0.0,
            deposit_keys: [None; 2],
            rain_keys: [false; 2],
            pointer: None,
            snow_line_range: elevation,
            snow_melt_max,
            sand_changed: false,
            last_frame: None,
        })
    }

    /// Seconds since start: frame count times the fixed step in test runs, the clock otherwise.
    fn app_time(&self) -> f64 {
        match self.fixed_step {
            Some(s) => (self.frame + 1) as f64 * s,
            None => self.started.elapsed().as_secs_f64(),
        }
    }

    fn set_color_map(&mut self, name: &str) -> Result<(), String> {
        let map = ColorMap::load(&self.etc.join(name))?;
        self.terrain.set_color_map(&self.gl, &map, &self.layout.base_plane);
        self.look.color_map = name.to_string();
        Ok(())
    }

    fn step_color_map(&mut self, delta: isize) {
        if self.color_maps.is_empty() {
            return;
        }
        let n = self.color_maps.len() as isize;
        self.color_map_index = (self.color_map_index as isize + delta).rem_euclid(n) as usize;
        let name = self.color_maps[self.color_map_index].clone();
        if let Err(e) = self.set_color_map(&name) {
            log::warn(&e);
        }
    }

    /// Applies a water command as Sandbox.cpp's control pipe does; table commands do nothing without a water table.
    fn water_command(&mut self, cmd: water::Command) {
        let ws = &mut self.water_settings;
        match cmd {
            water::Command::AddWater(d) => self.global_water_rate = water::add_rate(self.global_water_rate, d),
            water::Command::Speed(v) => ws.water_speed = v,
            water::Command::MaxSteps(n) => ws.water_max_steps = n,
            water::Command::RainStrength(v) => ws.rain_strength = v,
            cmd => {
                let Some(w) = self.water.as_mut() else { return };
                match cmd {
                    water::Command::Clear => w.request_clear(),
                    water::Command::Attenuation(a) => w.attenuation = (1.0 - a) as f32,
                    water::Command::EvaporationRate(v) => w.water_deposit = v,
                    water::Command::SnowLine(v) => w.snow_line = water::clamp(v, self.snow_line_range.0, self.snow_line_range.1) as f32,
                    water::Command::SnowMelt(v) => w.snow_melt = water::clamp(v, 0.0, self.snow_melt_max) as f32,
                    _ => {}
                }
            }
        }
    }

    /// The 1 and 2 keys (GlobalWaterTool): while held, add `globalWaterAddRate` or remove `globalWaterDrainRate` cm/s
    /// everywhere. R and F (LocalWaterTool): rain or dry under the pointer.
    fn water_key(&mut self, key: &str, pressed: bool) {
        match key {
            "1" | "2" => {
                let i = usize::from(key == "2");
                let amount = match (pressed, self.deposit_keys[i]) {
                    (true, None) => [self.water_settings.global_water_add_rate, -self.water_settings.global_water_drain_rate][i],
                    (false, Some(a)) => -a,
                    _ => return,
                };
                self.deposit_keys[i] = pressed.then_some(amount);
                if let Some(w) = self.water.as_mut() {
                    w.water_deposit += amount;
                }
            }
            "r" | "R" => self.rain_keys[0] = pressed,
            "f" | "F" => self.rain_keys[1] = pressed,
            _ => {}
        }
    }

    /// Lets go of every held water key, for when the window loses the keyboard.
    fn release_water_keys(&mut self) {
        for k in ["1", "2", "r", "f"] {
            self.water_key(k, false);
        }
    }

    /// The rain disc under the pointer while R or F is held: `adding / waterSpeed` cm/s (LocalWaterTool::addWater).
    fn pointer_rain(&self) -> Option<Rain> {
        if !self.rain_keys.contains(&true) {
            return None;
        }
        let center = water::pointer_on_plane(&self.projection, &self.layout.base_plane, self.viewport, self.pointer?)?;
        let ws = &self.water_settings;
        let adding = ws.rain_strength * (f32::from(u8::from(self.rain_keys[0])) - f32::from(u8::from(self.rain_keys[1])));
        Some(Rain { center, radius: ws.rain_radius, strength: (adding as f64 / ws.water_speed) as f32 })
    }

    /// Runs one command line (script or control port) and returns the answer.
    fn command(&mut self, line: &str) -> String {
        if let Some(cmd) = water::parse_command(line) {
            return match cmd {
                Ok(c) => {
                    self.water_command(c);
                    "ok".into()
                }
                Err(e) => e,
            };
        }
        let words: Vec<&str> = line.split_whitespace().collect();
        let on = |w: Option<&&str>| matches!(w.map(|s| s.to_ascii_lowercase()).as_deref(), Some("on" | "true" | "1"));
        match words.as_slice() {
            ["useContourLines", rest @ ..] => {
                self.look.use_contour_lines = on(rest.first());
                "ok".into()
            }
            ["contourLineSpacing", v] => match v.parse::<f32>() {
                Ok(s) if s > 0.0 => {
                    self.look.contour_line_spacing = s;
                    "ok".into()
                }
                _ => "error contourLineSpacing needs a number above 0".into(),
            },
            ["colorMap", name] => match self.set_color_map(name) {
                Ok(()) => "ok".into(),
                Err(e) => format!("error {e}"),
            },
            ["screenshot" | "dumpFiltered" | "dumpWater", _, ..] => {
                // The file name is the rest of the line, so it may hold spaces.
                let file = line.trim_start()[words[0].len()..].trim();
                self.pending_dumps.push((words[0].to_string(), PathBuf::from(file)));
                "ok".into()
            }
            ["ping", ..] => "pong".into(),
            [] => "error unknown command".into(),
            _ => "error unknown command".into(),
        }
    }

    /// One frame, in the fixed order of the shell scope: new depth, commands, water, drawing.
    fn frame(&mut self, events: &mut Vec<String>) -> Result<bool, String> {
        self.frame += 1;
        let new_depth = match &mut self.feed {
            Feed::Lockstep { file, filter } => match file.reader.next_frame().map_err(|e| e.to_string())? {
                Some(raw) => Some(filter.process(&raw.data).to_vec()),
                None => {
                    log::warn(&format!("Depth stream ended before frame {}; stopping", self.frame));
                    return Ok(false);
                }
            },
            Feed::Live { filter, .. } => filter.take_new().map(|f| f.data),
        };
        if let Some(d) = new_depth {
            self.terrain.set_depth_image(&self.gl, &d);
            self.last_depth = d;
            self.sand_changed = true;
        }
        if let Some(lines) = self.script.remove(&self.frame) {
            for l in lines {
                let answer = self.command(&l);
                if answer.starts_with("error") {
                    log::warn(&format!("Script frame {}: {l}: {answer}", self.frame));
                }
            }
        }
        for e in events.drain(..) {
            self.command(&e);
        }
        let now = Instant::now();
        let frame_time = self.last_frame.map_or(0.0, |t| now.duration_since(t).as_secs_f64());
        self.last_frame = Some(now);
        let ws = &self.water_settings;
        let rain = self.pointer_rain().filter(|r| r.strength.is_finite() && r.strength != 0.0);
        if let Some(water) = &mut self.water {
            // Sandbox::addGlobalWater runs only while the simulation does.
            let global = if ws.water_speed > 0.0 { self.global_water_rate / ws.water_speed as f32 } else { 0.0 };
            let total = (self.fixed_step.unwrap_or(frame_time) * ws.water_speed) as f32;
            let sand_changed = std::mem::take(&mut self.sand_changed);
            water.run_frame(&self.gl, &self.terrain, sand_changed, total, ws.water_max_steps, &Adders { global, rain });
        }
        unsafe {
            self.gl.viewport(0, 0, self.viewport.0 as i32, self.viewport.1 as i32);
            self.gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
        }
        let contour = self.look.use_contour_lines.then(|| 1.0 / self.look.contour_line_spacing);
        let time = self.app_time() as f32;
        let look = self.water.as_mut().map(|w| w.look(&self.gl, self.look.water_opacity, time));
        self.terrain.draw(&self.gl, self.viewport, &self.projection, contour, look.as_ref())?;
        if let (Some(w), Some(rain)) = (&self.water, self.pointer_rain()) {
            w.draw_marker(&self.gl, &self.projection, rain.center, rain.radius);
        }
        self.write_dumps()?;
        Ok(self.frames.is_none_or(|n| self.frame < n))
    }

    fn write_dumps(&mut self) -> Result<(), String> {
        let shots: Vec<PathBuf> = self.screenshots.iter().filter(|(f, _)| *f == self.frame).map(|(_, p)| p.clone()).collect();
        let mut dumps = std::mem::take(&mut self.pending_dumps);
        dumps.extend(shots.into_iter().map(|p| ("screenshot".to_string(), p)));
        for (kind, path) in dumps {
            match kind.as_str() {
                "screenshot" => {
                    let (w, h) = self.viewport;
                    let pic = Picture { width: w, height: h, rgb: crate::gl::read_window_rgb(&self.gl, w, h) };
                    pic.write_png(&path)?;
                }
                "dumpWater" => match &self.water {
                    Some(w) => {
                        let (ww, wh) = w.size();
                        dump::write(&path, "water", ww, wh, self.frame, &w.read_levels(&self.gl)).map_err(|e| e.to_string())?;
                    }
                    None => log::warn(&format!("Cannot write {}: no water in this run", path.display())),
                },
                _ => {
                    let (w, h) = self.depth_size;
                    dump::write(&path, "filtered", w, h, self.frame, &self.last_depth).map_err(|e| e.to_string())?;
                }
            }
        }
        Ok(())
    }
}

struct Running {
    sandbox: Sandbox,
    surface: Surface<WindowSurface>,
    context: PossiblyCurrentContext,
    window: Window,
}

struct App {
    opts: Options,
    running: Option<Running>,
    error: Option<String>,
    events: Vec<String>,
}

impl App {
    fn start(&mut self, el: &ActiveEventLoop) -> Result<Running, String> {
        let mut attrs = Window::default_attributes().with_title("AR Sandbox TC");
        match self.opts.window {
            Some((w, h)) => attrs = attrs.with_inner_size(winit::dpi::PhysicalSize::new(w, h)).with_resizable(false),
            None => {
                let monitor = match &self.opts.display {
                    Some(name) => Some(el.available_monitors().find(|m| m.name().as_deref() == Some(name)).ok_or_else(|| format!("There is no screen called {name}."))?),
                    None => el.primary_monitor(),
                };
                attrs = attrs.with_fullscreen(Some(Fullscreen::Borderless(monitor)));
            }
        }
        let template = ConfigTemplateBuilder::new().with_depth_size(24).with_alpha_size(0);
        let (window, config) = DisplayBuilder::new()
            .with_window_attributes(Some(attrs))
            .build(el, template, |configs| configs.reduce(|a, b| if !b.srgb_capable() && a.srgb_capable() { b } else { a }).expect("a GL config"))
            .map_err(|e| format!("This PC's graphics cannot open an OpenGL window: {e}"))?;
        let window = window.ok_or("The window could not be created.")?;
        let raw = window.window_handle().map_err(|e| e.to_string())?.as_raw();
        let ctx_attrs = ContextAttributesBuilder::new()
            .with_profile(GlProfile::Core)
            .with_context_api(ContextApi::OpenGl(Some(Version::new(3, 3))))
            .build(Some(raw));
        let display = config.display();
        let not_current = unsafe { display.create_context(&config, &ctx_attrs) }.map_err(|e| format!("This PC's graphics do not offer OpenGL 3.3: {e}"))?;
        let surface_attrs = window.build_surface_attributes(Default::default()).map_err(|e| e.to_string())?;
        let surface = unsafe { display.create_window_surface(&config, &surface_attrs) }.map_err(|e| e.to_string())?;
        let context = not_current.make_current(&surface).map_err(|e| e.to_string())?;
        let interval = if self.opts.fixed_step.is_some() { SwapInterval::DontWait } else { SwapInterval::Wait(NonZeroU32::MIN) };
        if let Err(e) = surface.set_swap_interval(&context, interval) {
            log::warn(&format!("Cannot set the swap interval: {e}"));
        }
        let gl = unsafe { glow::Context::from_loader_function_cstr(|s| display.get_proc_address(s)) };
        let size = window.inner_size();
        let viewport = (size.width as usize, size.height as usize);
        let line = unsafe {
            format!(
                "GLINFO vendor={} renderer={} version={} srgb={}",
                gl.get_parameter_string(glow::VENDOR),
                gl.get_parameter_string(glow::RENDERER),
                gl.get_parameter_string(glow::VERSION),
                u8::from(gl.is_enabled(glow::FRAMEBUFFER_SRGB))
            )
        };
        println!("{line}");
        log::info(&line);
        let sandbox = Sandbox::new(gl, &self.opts, viewport)?;
        Ok(Running { sandbox, surface, context, window })
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.running.is_none() {
            match self.start(el) {
                Ok(r) => self.running = Some(r),
                Err(e) => {
                    self.error = Some(e);
                    el.exit();
                }
            }
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(r) = self.running.as_mut() else { return };
        match event {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::KeyboardInput { event, .. } if !event.repeat => match (event.logical_key.as_ref(), event.state == ElementState::Pressed) {
                (Key::Named(NamedKey::Escape), true) => el.exit(),
                (Key::Character("3"), true) => r.sandbox.step_color_map(-1),
                (Key::Character("4"), true) => r.sandbox.step_color_map(1),
                (Key::Character(k), pressed) => r.sandbox.water_key(k, pressed),
                _ => {}
            },
            WindowEvent::CursorMoved { position, .. } => r.sandbox.pointer = Some((position.x, position.y)),
            WindowEvent::CursorLeft { .. } => r.sandbox.pointer = None,
            WindowEvent::Focused(false) => r.sandbox.release_water_keys(),
            WindowEvent::RedrawRequested => {
                match r.sandbox.frame(&mut self.events) {
                    Ok(true) => {}
                    Ok(false) => el.exit(),
                    Err(e) => {
                        self.error = Some(e);
                        el.exit();
                    }
                }
                if let Err(e) = r.surface.swap_buffers(&r.context) {
                    log::warn(&format!("Cannot show the frame: {e}"));
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _el: &ActiveEventLoop) {
        if let Some(r) = &self.running {
            r.window.request_redraw();
        }
    }

    fn exiting(&mut self, _el: &ActiveEventLoop) {
        if let Some(mut r) = self.running.take() {
            if let Feed::Live { source, .. } = &mut r.sandbox.feed {
                source.stop();
            }
            r.sandbox.terrain.delete(&r.sandbox.gl);
            if let Some(w) = &r.sandbox.water {
                w.delete(&r.sandbox.gl);
            }
        }
    }
}

/// Runs the sandbox until Esc, the window closing, or the end of `--frames`.
pub fn run(opts: Options) -> Result<(), String> {
    let el = EventLoop::new().map_err(|e| format!("Cannot open a window on this display: {e}"))?;
    let mut app = App { opts, running: None, error: None, events: Vec::new() };
    el.run_app(&mut app).map_err(|e| e.to_string())?;
    match app.error {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn top_down_view_maps_box_into_window() {
        let layout = BoxLayout::parse("(0.0, 0.0, 1.0), -100.0\n(-50, -40, -100)\n(50, -40, -100)\n(-50, 40, -100)\n(50, 40, -100)\n").unwrap();
        let m = top_down_view(&layout, (-10.0, 20.0), 1.0);
        let p = geom::transform(&m, [50.0, 40.0, -100.0, 1.0]);
        assert!((p[0] - 1.0).abs() < 1e-12 && (p[1] - 0.8).abs() < 1e-12, "{p:?}");
        let hi = geom::transform(&m, [0.0, 0.0, -80.0, 1.0]);
        let lo = geom::transform(&m, [0.0, 0.0, -110.0, 1.0]);
        assert!((hi[2] + 1.0).abs() < 1e-12 && (lo[2] - 1.0).abs() < 1e-12, "{hi:?} {lo:?}");
    }

    #[test]
    fn script_lines_parse() {
        let dir = std::env::temp_dir().join(format!("arsandbox-tc-script-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("s.txt");
        std::fs::write(&p, "# comment\n150 addWater 0.8\n\n150 screenshot a.png # note\n").unwrap();
        let s = load_script(&p).unwrap();
        assert_eq!(s[&150], vec!["addWater 0.8".to_string(), "screenshot a.png".to_string()]);
        std::fs::write(&p, "0 ping\n").unwrap();
        assert!(load_script(&p).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
