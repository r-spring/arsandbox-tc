// AR Sandbox TC: the window and the frame loop.
// Copyright (C) 2026 the AR Sandbox TC authors. Based on Sandbox.cpp of the AR Sandbox by Oliver Kreylos.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

mod editor;

use crate::boxlayout::BoxLayout;
use crate::colormap::{self, ColorMap, Stop};
use crate::control::{self, Command, ControlPort, Request};
use crate::depth::{self, file::DepthFile, file::FileSource, mark_no_reading, DepthSource, RawFrame};
use crate::filter::{FilterSettings, FilterThread, FrameFilter};
use crate::geom::{self, Mat4, Plane, Vec3};
use crate::gl::{glow, GpuTimer};
use crate::pad::Pads;
use crate::picture::Picture;
use crate::sculpt::Sculpt;
use crate::settings::{self, ColorMode, Settings, WaterLookMode, WaterSolver};
use crate::setup::{projector, ui::SCREEN_FILE, ui::WINDOW_FILE};
use crate::layers::{Layer, Layers, WaterGrids};
use crate::remote::readback::{self, AsyncReadback};
use crate::remote::server::{RawGridUpdate, RemoteServer};
use crate::remote::{LookState, QuantRange};
use crate::terrain::{Terrain, WaterLook};
use crate::water::{self, Adders, Rain, Water, WaterSettings};
use crate::world::{self, World};
use crate::{dump, log, platform};
use glow::HasContext;
use glutin::config::{Config, ConfigTemplateBuilder, GlConfig};
use glutin::context::{ContextApi, ContextAttributesBuilder, GlProfile, NotCurrentGlContext, PossiblyCurrentContext, PossiblyCurrentGlContext, Version};
use glutin::display::{GetGlDisplay, GlDisplay};
use glutin::surface::{GlSurface, Surface, SurfaceAttributesBuilder, SwapInterval, WindowSurface};
use glutin_winit::{DisplayBuilder, GlWindow};
use raw_window_handle::HasWindowHandle;
use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::Key;
use winit::window::{Fullscreen, Window, WindowId};

/// How the program was started (command line); everything else comes from the settings file.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// A depth source as `depth::open` takes it; the `source` setting when not given.
    pub source: Option<String>,
    pub box_layout: Option<PathBuf>,
    pub projector_matrix: Option<PathBuf>,
    pub window: Option<(u32, u32)>,
    pub display: Option<String>,
    pub frames: Option<u64>,
    pub fixed_step: Option<f64>,
    pub script: Option<PathBuf>,
    /// `--cpp-edge-walls`: the C++ program's leaking edge walls, for the comparisons with it (tools/g1).
    pub cpp_edge_walls: bool,
    /// `--editor`: the look editor opens with the sandbox.
    pub editor: bool,
    /// `--remote [port|ip:port]`: serve live 3D sandbox grids over TCP.
    pub remote: Option<SocketAddr>,
    /// `--remote-fps <hz>`: override `remoteFps` for this run.
    pub remote_fps: Option<u32>,
    pub screenshots: Vec<(u64, PathBuf)>,
    /// The settings file; `platform::settings_file()` when not given. A missing file means the defaults.
    pub settings: Option<PathBuf>,
    pub shaders: PathBuf,
    pub etc: PathBuf,
}

impl Options {
    pub fn settings_file(&self) -> PathBuf {
        self.settings.clone().unwrap_or_else(platform::settings_file)
    }

    /// The folder relative file names in the settings are taken from.
    fn settings_dir(&self) -> PathBuf {
        self.settings_file().parent().map_or_else(|| PathBuf::from("."), Path::to_path_buf)
    }

    /// A run that ends by itself (tests): errors end it at once instead of waiting on screen.
    fn test_run(&self) -> bool {
        self.frames.is_some() || self.fixed_step.is_some()
    }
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
    let aspect = if aspect.is_finite() && aspect > 0.0 { aspect } else { 1.0 };
    if hy > 0.0 && hx / hy > aspect {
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

/// A source that is a camera, not a recording or the built-in landscapes: one that can be missing at start.
fn is_camera(spec: &str) -> bool {
    !matches!(spec.split(':').next().unwrap_or("").to_ascii_lowercase().as_str(), "synthetic" | "file")
}

/// The warning when the window differs from the one the projector was set up in (`projector-window.txt`).
fn window_mismatch(text: &str, viewport: (usize, usize)) -> Option<String> {
    let line = text.lines().find_map(|l| l.strip_prefix("window "))?;
    let (w, h) = line.trim().split_once(' ')?;
    let set_up = (w.parse::<usize>().ok()?, h.trim().parse::<usize>().ok()?);
    (set_up != viewport).then(|| {
        format!(
            "The projector was set up in a {}x{} window, but this one is {}x{}: the picture will not line up with \
             the sand. Run the set-up again.",
            set_up.0, set_up.1, viewport.0, viewport.1
        )
    })
}

/// What a key does, by the settings' key names (`keyQuit` and the others).
#[derive(Clone, Copy, Debug, PartialEq)]
enum KeyAction {
    Quit,
    ColorMap(isize),
    World(isize),
    Editor,
    /// Rain everywhere, drain everywhere, rain at the pointer, dry at the pointer: held.
    Water(usize),
    /// Raise, dig the sand under the pointer: held.
    Sculpt(usize),
}

/// Every action a key, mouse button or controller button can do: its setting, and its name in the editor's Controls.
const ACTIONS: [(&str, &str, KeyAction); 12] = [
    ("keyEditor", "Show or hide the editor", KeyAction::Editor),
    ("keyNextWorld", "Next world", KeyAction::World(1)),
    ("keyPreviousWorld", "Previous world", KeyAction::World(-1)),
    ("keyNextColorMap", "Next sand colours", KeyAction::ColorMap(1)),
    ("keyPreviousColorMap", "Previous sand colours", KeyAction::ColorMap(-1)),
    ("keyRain", "Rain everywhere (held)", KeyAction::Water(0)),
    ("keyDrain", "Drain everywhere (held)", KeyAction::Water(1)),
    ("keyRainAtPointer", "Rain under the pointer (held)", KeyAction::Water(2)),
    ("keyDryAtPointer", "Dry under the pointer (held)", KeyAction::Water(3)),
    ("keyRaiseSand", "Raise the sand under the pointer (held)", KeyAction::Sculpt(0)),
    ("keyDigSand", "Dig the sand under the pointer (held)", KeyAction::Sculpt(1)),
    ("keyQuit", "Quit", KeyAction::Quit),
];

/// The inputs in a control setting's list, such as `E, MouseMiddle, Pad button 3`.
fn bindings(value: &str) -> impl Iterator<Item = &str> {
    value.split(',').map(str::trim).filter(|b| !b.is_empty())
}

/// Reads a control setting's string directly, avoiding `Settings::get`'s full TOML round-trip per input event.
fn action_value<'a>(s: &'a Settings, setting: &str) -> &'a str {
    match setting {
        "keyEditor" => &s.key_editor,
        "keyNextWorld" => &s.key_next_world,
        "keyPreviousWorld" => &s.key_previous_world,
        "keyNextColorMap" => &s.key_next_color_map,
        "keyPreviousColorMap" => &s.key_previous_color_map,
        "keyRain" => &s.key_rain,
        "keyDrain" => &s.key_drain,
        "keyRainAtPointer" => &s.key_rain_at_pointer,
        "keyDryAtPointer" => &s.key_dry_at_pointer,
        "keyRaiseSand" => &s.key_raise_sand,
        "keyDigSand" => &s.key_dig_sand,
        "keyQuit" => &s.key_quit,
        _ => "",
    }
}

/// What the key, mouse button or controller button of this name does.
fn key_action(s: &Settings, name: &str) -> Option<KeyAction> {
    ACTIONS.iter().find(|(setting, ..)| bindings(action_value(s, setting)).any(|b| b.eq_ignore_ascii_case(name))).map(|a| a.2)
}

/// A mouse button's name as the control settings write it.
fn mouse_name(b: MouseButton) -> std::borrow::Cow<'static, str> {
    match b {
        MouseButton::Left => std::borrow::Cow::Borrowed("MouseLeft"),
        MouseButton::Right => std::borrow::Cow::Borrowed("MouseRight"),
        MouseButton::Middle => std::borrow::Cow::Borrowed("MouseMiddle"),
        MouseButton::Back => std::borrow::Cow::Borrowed("MouseBack"),
        MouseButton::Forward => std::borrow::Cow::Borrowed("MouseForward"),
        MouseButton::Other(n) => std::borrow::Cow::Owned(format!("Mouse{n}")),
    }
}

/// The name of a key as the settings write it: the character, or the named key (`Escape`, `F1`, `Space`).
fn key_name(key: &Key) -> Option<String> {
    match key.as_ref() {
        Key::Character(c) => Some(c.to_string()),
        Key::Named(n) => Some(format!("{n:?}")),
        _ => None,
    }
}

/// The plane to colour heights from: `heightMapPlane` when set, the base plane otherwise.
fn color_plane(s: &Settings, layout: &BoxLayout) -> Plane {
    s.height_map_plane.map_or(layout.base_plane, |p| Plane { normal: [p[0], p[1], p[2]], offset: p[3] })
}

fn water_settings(s: &Settings) -> WaterSettings {
    WaterSettings {
        water_table_size: (s.water_table_size[0] as usize, s.water_table_size[1] as usize),
        water_solver: s.water_solver,
        water_look: s.water_look,
        water_speed: s.water_speed,
        water_max_steps: s.water_max_steps,
        water_min_time_step: s.water_min_time_step as f32,
        water_amortize_cfl: s.water_amortize_cfl,
        water_edge_walls: s.water_edge_walls,
        cpp_edge_walls: false,
        rain_elevation_range: (s.rain_elevation_range[0], s.rain_elevation_range[1]),
        rain_strength: s.rain_strength as f32,
        global_water_add_rate: s.global_water_add_rate as f32,
        global_water_drain_rate: s.global_water_drain_rate as f32,
        snow_line: s.snow_line,
        snow_melt: s.snow_melt,
        evaporation_rate: s.evaporation_rate,
        rain_radius: s.rain_radius,
    }
}

/// Optional non-blocking per-pass GPU timer ring enabled by `SARNDBOX_BENCH=1`.
struct BenchProfiler {
    water: GpuTimer,
    layers: GpuTimer,
    terrain: GpuTimer,
    frames: u64,
    sum_frame_ms: f64,
    sum_water_ms: f64,
    sum_layers_ms: f64,
    sum_terrain_ms: f64,
    sum_steps: u64,
}

impl BenchProfiler {
    fn new(gl: &glow::Context) -> Option<Self> {
        if std::env::var("SARNDBOX_BENCH").as_deref() != Ok("1") {
            return None;
        }
        let water = GpuTimer::new(gl).ok()?;
        let layers = match GpuTimer::new(gl) {
            Ok(t) => t,
            Err(_) => {
                water.delete(gl);
                return None;
            }
        };
        let terrain = match GpuTimer::new(gl) {
            Ok(t) => t,
            Err(_) => {
                water.delete(gl);
                layers.delete(gl);
                return None;
            }
        };
        Some(BenchProfiler { water, layers, terrain, frames: 0, sum_frame_ms: 0.0, sum_water_ms: 0.0, sum_layers_ms: 0.0, sum_terrain_ms: 0.0, sum_steps: 0 })
    }

    fn delete(&self, gl: &glow::Context) {
        if self.frames > 0 {
            let n = self.frames as f64;
            eprintln!(
                "BENCH_SUMMARY frames={} avg_ms={:.3} fps={:.1} water_gpu_ms={:.3} layers_gpu_ms={:.3} terrain_gpu_ms={:.3} avg_steps={:.2}",
                self.frames,
                self.sum_frame_ms / n,
                1000.0 / (self.sum_frame_ms / n).max(1.0e-6),
                self.sum_water_ms / n,
                self.sum_layers_ms / n,
                self.sum_terrain_ms / n,
                self.sum_steps as f64 / n,
            );
        }
        self.water.delete(gl);
        self.layers.delete(gl);
        self.terrain.delete(gl);
    }
}

enum Feed {
    /// One depth frame read and filtered per drawn frame (`--fixed-step` with a recorded stream).
    Lockstep { file: DepthFile, filter: Box<FrameFilter>, valid: (u16, u16) },
    /// The same for a built-in landscape: the next generated frame per drawn frame, so test pictures repeat exactly.
    SyntheticLockstep { generator: Box<depth::synth::SceneGenerator>, filter: Box<FrameFilter>, valid: (u16, u16) },
    Live { filter: FilterThread, source: Box<dyn DepthSource> },
}

#[derive(Clone, Copy, Debug)]
enum DumpKind {
    Screenshot,
    Filtered,
    Water,
}

fn same_bits(a: &[f32], b: &[f32]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits())
}

struct Sandbox {
    gl: Arc<glow::Context>,
    terrain: Terrain,
    /// The settings in use: the file's, then changed by commands.
    settings: Settings,
    settings_dir: PathBuf,
    /// `sandbox.toml`, where the editor saves the controls.
    settings_file: PathBuf,
    layout: BoxLayout,
    color_maps: Vec<String>,
    color_map_index: usize,
    projection: Mat4,
    viewport: (usize, usize),
    feed: Feed,
    depth_size: (usize, usize),
    last_depth: Vec<f32>,
    raw_scratch: Vec<u16>,
    depth_scratch: Vec<f32>,
    sculpt_scratch: Vec<f32>,
    depth_uploaded: bool,
    frame: u64,
    started: Instant,
    script: BTreeMap<u64, Vec<String>>,
    screenshots: Vec<(u64, PathBuf)>,
    frames: Option<u64>,
    fixed_step: Option<f64>,
    shaders: PathBuf,
    etc: PathBuf,
    bench: Option<BenchProfiler>,
    pending_dumps: Vec<(DumpKind, PathBuf)>,
    /// Lines shown on screen over the sand, such as "no camera".
    notices: Vec<String>,
    quit: bool,
    /// `None` when `waterSpeed` was 0 or less at start, as in the C++ program.
    water: Option<Water>,
    water_settings: WaterSettings,
    /// The full-area water source in cm/s (`addWater`); only commands change it.
    global_water_rate: f32,
    /// The amounts the rain and drain keys added to the water deposit when pressed, taken back on release.
    deposit_keys: [Option<f32>; 2],
    /// Rain and dry at the pointer held.
    rain_keys: [bool; 2],
    /// The mouse pointer in window pixels, top row 0.
    pointer: Option<(f64, f64)>,
    /// Sand raised and dug with the mouse; the left and right buttons held.
    sculpt: Option<Sculpt>,
    sculpt_buttons: [bool; 2],
    /// The ranges the C++ water dialog's sliders hold `snowLine` and `snowMelt` to.
    snow_line_range: (f64, f64),
    snow_melt_max: f64,
    sand_changed: bool,
    last_frame: Option<Instant>,
    /// The settings as the sandbox started, which a world's look goes back to before it sets its own.
    start_settings: Settings,
    /// The animation layers on the sand, drawn by `layer_gpu` (`None` when the graphics cannot draw them).
    layers: Vec<Layer>,
    layer_gpu: Option<Layers>,
    /// The latest animation errors, for the editor.
    layer_errors: Vec<String>,
    had_active_layers: bool,
    /// The user's folder first, then the program's.
    world_dirs: Vec<PathBuf>,
    animation_dirs: Vec<PathBuf>,
    /// The world shown, by file name.
    world: Option<String>,
    /// Colours edited in the editor and not saved yet; shown instead of `heightColorMap`'s.
    preview_stops: Option<Vec<Stop>>,
    /// The elevation range of the view from above, when there is no projector calibration.
    top_down: Option<(f64, f64)>,
    /// `projector-window.txt`, the window the calibration was made in, when the calibration is the settings'.
    window_text: Option<String>,
    /// Optional 3D streaming server and GPU readback ring (`--remote` or `remoteEnabled = true`).
    remote_server: Option<RemoteServer>,
    remote_readback: Option<AsyncReadback>,
    remote_look_key: Option<(u64, bool, u32, u32, [u64; 3], [u64; 3], u64, u64)>,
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

/// The file a command on the control port names: a bare name, in the `screenshots` folder of the settings folder.
/// Any program on this PC can reach the port, so it does not choose where the sandbox writes.
fn port_file(settings_dir: &Path, file: &mut String) -> Result<(), String> {
    let name = Path::new(file.as_str());
    if name.file_name() != Some(name.as_os_str()) {
        return Err("give a file name only: the control port writes into the screenshots folder".into());
    }
    let dir = settings_dir.join("screenshots");
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
    *file = dir.join(name).to_string_lossy().into_owned();
    Ok(())
}

/// A file named in the settings: a full path, or a name in the settings folder.
pub(crate) fn in_dir(dir: &Path, name: &str) -> PathBuf {
    let p = Path::new(name);
    if p.is_absolute() { p.to_path_buf() } else { dir.join(p) }
}

/// A colour map by name: a full path, the user's own in the settings folder, or one of the program's.
fn find_color_map(dir: &Path, etc: &Path, name: &str) -> PathBuf {
    let own = in_dir(dir, name);
    if own.is_file() { own } else { etc.join(name) }
}

impl Sandbox {
    fn new(gl: Arc<glow::Context>, opts: &Options, settings: Settings, viewport: (usize, usize)) -> Result<Sandbox, String> {
        let s = settings;
        let dir = opts.settings_dir();
        let mut notices = Vec::new();
        let spec = opts.source.clone().unwrap_or_else(|| s.source.clone());
        let lockstep_file = spec.strip_prefix("file:").filter(|_| opts.fixed_step.is_some());
        let mut file_source = None;
        let mut live_source: Option<Box<dyn DepthSource>> = None;
        if let Some(prefix) = lockstep_file {
            file_source = Some(FileSource::open(prefix).map_err(|e| format!("Cannot play the recording: {e}"))?);
        } else {
            live_source = Some(match depth::open(&spec, s.smooth_depth) {
                Ok(src) => src,
                Err(e) if is_camera(&spec) && !opts.test_run() => {
                    let note = format!("{e} Showing a built-in landscape instead.");
                    log::warn(&note);
                    notices.push(note);
                    depth::open(&format!("synthetic:{}", depth::synth::DEFAULT_SCENE), false)?
                }
                Err(e) => return Err(e),
            });
        }
        let src: &dyn DepthSource = match (&file_source, &live_source) {
            (Some(f), _) => f,
            (_, Some(l)) => l.as_ref(),
            _ => unreachable!("one of the two is opened"),
        };
        let (depth_size, intrinsics, valid) = (src.size(), src.intrinsics(), src.valid_depth());
        log::info(&format!("Depth source: {}", src.describe()));

        // A source that knows its own box (the built-in landscapes) is shown from above: the settings folder's box
        // layout and projector calibration belong to the camera.
        let own_layout = if opts.box_layout.is_none() { src.box_layout() } else { None };
        let layout = match own_layout.clone() {
            Some(l) => l,
            None => {
                let path = opts.box_layout.clone().unwrap_or_else(|| in_dir(&dir, &s.box_layout_file));
                BoxLayout::read(&path).map_err(|e| match e.kind() {
                    std::io::ErrorKind::NotFound if opts.box_layout.is_none() => {
                        "The sandbox is not set up yet: there is no box layout. Start the set-up first (arsandbox-tc --setup).".to_string()
                    }
                    _ => format!("Cannot read the box layout {}: {e}", path.display()),
                })?
            }
        };
        let map = ColorMap::load(&find_color_map(&dir, &opts.etc, &s.height_color_map))?;
        // The valid elevations are those the colour map covers (Sandbox.cpp intersects the two ranges).
        let elevation = (s.elevation_range[0].max(map.min), s.elevation_range[1].min(map.max));
        let filter_settings = FilterSettings {
            num_averaging_slots: s.num_averaging_slots,
            min_num_samples: s.min_num_samples,
            max_variance: s.max_variance,
            hysteresis: s.hysteresis as f32,
            ..FilterSettings::default()
        };
        let correction = src.pixel_correction().unwrap_or_default();
        let filter = FrameFilter::for_sandbox(depth_size.0, depth_size.1, &filter_settings, correction, &intrinsics.depth_projection, &layout.base_plane, elevation);
        let lockstep_scene = spec.strip_prefix("synthetic:").filter(|_| opts.fixed_step.is_some()).and_then(depth::synth::scene_from_name);
        let feed = match (file_source, live_source) {
            (Some(mut f), _) => Feed::Lockstep { file: f.take_reader().expect("fresh source"), filter: Box::new(filter), valid },
            (_, Some(_)) if lockstep_scene.is_some() => {
                let generator = Box::new(depth::synth::SceneGenerator::new(lockstep_scene.expect("checked")));
                Feed::SyntheticLockstep { generator, filter: Box::new(filter), valid }
            }
            (_, Some(mut source)) => {
                let thread = FilterThread::start(filter);
                let mut sink = thread.sink();
                source.start(Box::new(move |mut f: RawFrame| {
                    mark_no_reading(&mut f.data, valid);
                    sink(f)
                }));
                Feed::Live { filter: thread, source }
            }
            _ => unreachable!("one of the two is opened"),
        };

        let mut terrain = Terrain::new(&gl, &opts.shaders, depth_size, &intrinsics, &layout.base_plane)?;
        terrain.set_color_map(&gl, &map, &color_plane(&s, &layout));
        let mut water_settings = WaterSettings { cpp_edge_walls: opts.cpp_edge_walls, ..water_settings(&s) };
        if opts.cpp_edge_walls {
            // G1 C++ parity flag forces original 640x480 reference solver and classic flat shading.
            water_settings.water_table_size = (640, 480);
            water_settings.water_solver = WaterSolver::Reference;
            water_settings.water_look = WaterLookMode::Classic;
        }
        let water = if water_settings.water_speed > 0.0 {
            let mut w = Water::new(&gl, &opts.shaders, &water_settings, &layout, elevation)?;
            w.attenuation = (1.0 - s.water_attenuation) as f32;
            Some(w)
        } else {
            None
        };
        let bench = BenchProfiler::new(&gl);
        let snow_melt_max = 10f64.powf((water_settings.snow_melt as f32 as f64).log10().ceil() + 1.0);

        let matrix = opts.projector_matrix.clone().or_else(|| {
            let p = in_dir(&dir, &s.projector_matrix_file);
            (own_layout.is_none() && p.exists()).then_some(p)
        });
        let mut window_text = None;
        let projection = match &matrix {
            Some(p) => {
                if opts.projector_matrix.is_none() {
                    let window = std::fs::read_to_string(dir.join(WINDOW_FILE)).unwrap_or_default();
                    notices.extend(window_mismatch(&window, viewport));
                    window_text = Some(window);
                }
                projector::read_matrix(p).map_err(|e| format!("Cannot read the projector calibration {}: {e}", p.display()))?
            }
            None => {
                if own_layout.is_none() && !opts.test_run() {
                    notices.push("The projector is not set up yet: showing the box from above. Run the set-up to line the picture up with the sand.".into());
                }
                log::info("No projector calibration: showing the box from above.");
                let aspect = if viewport.1 > 0 && viewport.0 > 0 { viewport.0 as f64 / viewport.1 as f64 } else { 1.0 };
                top_down_view(&layout, elevation, aspect)
            }
        };
        for n in &notices {
            log::warn(n);
        }
        let script = match &opts.script {
            Some(p) => load_script(p)?,
            None => BTreeMap::new(),
        };
        let mut color_maps: Vec<String> = std::fs::read_dir(&opts.etc)
            .map(|d| d.filter_map(|e| e.ok()?.file_name().into_string().ok()).filter(|n| n.to_ascii_lowercase().ends_with(".cpt")).collect())
            .unwrap_or_default();
        color_maps.sort();
        let color_map_index = color_maps.iter().position(|n| *n == s.height_color_map).unwrap_or(0);
        let layer_gpu = match Layers::new(&gl, &layout, elevation) {
            Ok(l) => Some(l),
            Err(e) => {
                log::warn(&e);
                None
            }
        };
        unsafe {
            gl.enable(glow::DEPTH_TEST);
            gl.depth_func(glow::LEQUAL);
            gl.clear_color(0.0, 0.0, 0.0, 1.0);
        }
        let sculpt = Sculpt::new(depth_size, &intrinsics.depth_projection, &layout.base_plane, elevation);
        let remote_addr = opts.remote.or_else(|| s.remote_enabled.then(|| SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), s.remote_port)));
        let (remote_server, remote_readback) = match remote_addr {
            Some(addr) => {
                let grid_size = water.as_ref().map_or((s.water_table_size[0] as usize, s.water_table_size[1] as usize), Water::size);
                let cell_size = match water.as_ref() {
                    Some(w) => w.cell_size(),
                    None => readback::box_geometry(&layout, grid_size, elevation)?.0,
                };
                let quant = QuantRange::with_margin(elevation.0 as f32, elevation.1 as f32);
                let fps = opts.remote_fps.unwrap_or(s.remote_fps).clamp(1, 60) as f32;
                let has_water = water.as_ref().is_some_and(Water::has_water);
                let has_snow = water.as_ref().is_some_and(Water::has_snow);
                let server = RemoteServer::start(addr, grid_size, cell_size, quant, fps, has_water, has_snow)?;
                let rb = AsyncReadback::new(&gl, grid_size, &layout, elevation, water.is_some())?;
                say(&format!("REMOTEPORT {}", server.port()));
                log::info(&format!("3D remote streaming listening on {} ({}x{} @ {:.0} fps)", server.addr(), grid_size.0, grid_size.1, fps));
                (Some(server), Some(rb))
            }
            None => (None, None),
        };
        Ok(Sandbox {
            gl,
            terrain,
            settings: s.clone(),
            settings_dir: dir.clone(),
            settings_file: opts.settings_file(),
            layout,
            color_maps,
            color_map_index,
            projection,
            viewport,
            feed,
            depth_size,
            last_depth: vec![0.0; depth_size.0 * depth_size.1],
            raw_scratch: Vec::new(),
            depth_scratch: Vec::new(),
            sculpt_scratch: Vec::new(),
            depth_uploaded: false,
            frame: 0,
            started: Instant::now(),
            script,
            screenshots: opts.screenshots.clone(),
            frames: opts.frames,
            fixed_step: opts.fixed_step,
            shaders: opts.shaders.clone(),
            etc: opts.etc.clone(),
            bench,
            pending_dumps: Vec::new(),
            notices,
            quit: false,
            water,
            water_settings,
            global_water_rate: 0.0,
            deposit_keys: [None; 2],
            rain_keys: [false; 2],
            pointer: None,
            sculpt,
            sculpt_buttons: [false; 2],
            snow_line_range: elevation,
            snow_melt_max,
            sand_changed: false,
            last_frame: None,
            start_settings: s.clone(),
            layers: Vec::new(),
            layer_gpu,
            layer_errors: Vec::new(),
            had_active_layers: false,
            world_dirs: vec![dir.join("worlds"), opts.etc.join("worlds")],
            animation_dirs: vec![dir.join("animations"), opts.shaders.join("animations")],
            world: None,
            preview_stops: None,
            top_down: matrix.is_none().then_some(elevation),
            window_text,
            remote_server,
            remote_readback,
            remote_look_key: None,
        })
    }

    /// Seconds since start: frame count times the fixed step in test runs, the clock otherwise.
    fn app_time(&self) -> f64 {
        match self.fixed_step {
            Some(s) => (self.frame + 1) as f64 * s,
            None => self.started.elapsed().as_secs_f64(),
        }
    }

    /// Loads `heightColorMap` and colours from `heightMapPlane`, or the base plane.
    fn load_color_map(&mut self) -> Result<(), String> {
        let map = ColorMap::load(&find_color_map(&self.settings_dir, &self.etc, &self.settings.height_color_map))?;
        self.preview_stops = None;
        self.terrain.set_color_map(&self.gl, &map, &color_plane(&self.settings, &self.layout));
        Ok(())
    }

    fn step_color_map(&mut self, delta: isize) {
        if self.color_maps.is_empty() {
            return;
        }
        let n = self.color_maps.len() as isize;
        self.color_map_index = (self.color_map_index as isize + delta).rem_euclid(n) as usize;
        let name = self.color_maps[self.color_map_index].clone();
        if let Err(e) = self.set("heightColorMap", &name) {
            log::warn(&e);
        }
    }

    fn worlds(&self) -> Vec<(String, PathBuf)> {
        world::named_files(&self.world_dirs, "toml")
    }

    /// Shows a world: its look settings over the sandbox's own, and its layers. A setting that cannot be used stops
    /// it there, with the error.
    fn show_world(&mut self, name: &str, path: &Path) -> Result<(), String> {
        let w = World::load(path)?;
        let values = w.look_values(&self.start_settings);
        // Check the colour map exists before mutating settings partway through.
        if let Some((_, map_name)) = values.iter().find(|(n, _)| *n == "heightColorMap") {
            let map_path = find_color_map(&self.settings_dir, &self.etc, map_name);
            if !map_path.is_file() {
                return Err(format!("the world {name}: cannot find colour map {map_name}"));
            }
        }
        for (n, v) in values {
            if self.settings.get(n)? != v {
                self.set(n, &v).map_err(|e| format!("the world {name}: {e}"))?;
            }
        }
        // Edited colours belong to the world they were made on, also when the next one has the same colour map.
        if self.preview_stops.is_some() {
            self.load_color_map()?;
        }
        self.layers = w.layers;
        self.layer_errors.clear();
        self.world = Some(name.to_string());
        log::info(&format!("World {name}"));
        Ok(())
    }

    fn show_world_named(&mut self, name: &str) -> Result<(), String> {
        let found = self.worlds().into_iter().find(|(n, _)| n.eq_ignore_ascii_case(name));
        let (n, p) = found.ok_or_else(|| format!("there is no world called {name}"))?;
        self.show_world(&n, &p)
    }

    /// The next (1) or previous (-1) world in name order; the first or last when none is shown.
    fn step_world(&mut self, delta: isize) -> Result<(), String> {
        let worlds = self.worlds();
        if worlds.is_empty() {
            return Err("there are no worlds".into());
        }
        let n = worlds.len() as isize;
        let at = self.world.as_ref().and_then(|w| worlds.iter().position(|(m, _)| m.eq_ignore_ascii_case(w)));
        let i = match at {
            Some(i) => (i as isize + delta).rem_euclid(n),
            None if delta > 0 => 0,
            None => n - 1,
        } as usize;
        let (name, path) = &worlds[i];
        self.show_world(name, path)
    }

    /// The colours of the map shown: the edited ones, else the file's.
    fn color_stops(&self) -> Result<Vec<Stop>, String> {
        match &self.preview_stops {
            Some(s) => Ok(s.clone()),
            None => colormap::load_stops(&find_color_map(&self.settings_dir, &self.etc, &self.settings.height_color_map)),
        }
    }

    /// Shows edited colours on the sand until they are saved or another colour map is chosen.
    fn preview_colors(&mut self, stops: Vec<Stop>) -> Result<(), String> {
        let map = ColorMap::from_stops(&stops)?;
        self.terrain.set_color_map(&self.gl, &map, &color_plane(&self.settings, &self.layout));
        self.preview_stops = Some(stops);
        Ok(())
    }

    /// Saves what is shown as a world in the user's world folder, with edited colours as a colour map of the same
    /// name, and shows it as that world. Returns the world file.
    fn save_world(&mut self, name: &str, label: &str) -> Result<PathBuf, String> {
        let name = world::file_name(name).ok_or("Give the world a name.")?;
        // Names are matched ignoring case: saving "beach" over "Beach" keeps one file, not two that hide each other.
        let name = self.worlds().into_iter().map(|(n, _)| n).find(|n| n.eq_ignore_ascii_case(&name)).unwrap_or(name);
        // Through a temporary file: a power cut while saving leaves the old world, not an empty one.
        let write = |path: &Path, text: &str| {
            std::fs::create_dir_all(path.parent().expect("a folder"))
                .and_then(|_| dump::write_atomic(path, text.as_bytes(), &[]))
                .map_err(|e| format!("Cannot write {}: {e}", path.display()))
        };
        if let Some(stops) = self.preview_stops.clone() {
            let file = format!("colormaps/{name}.cpt");
            write(&self.settings_dir.join(&file), &colormap::cpt_text(&stops))?;
            self.set("heightColorMap", &file)?;
        }
        let path = self.settings_dir.join("worlds").join(format!("{name}.toml"));
        write(&path, &World::of(label.trim(), &self.settings, &self.layers).to_toml())?;
        self.world = Some(name);
        Ok(path)
    }

    /// Changes one setting while running, as Sandbox.cpp's control pipe does. Settings that only take effect at
    /// start are refused, so a command never looks as if it worked when it did not; a refused change changes nothing.
    fn set(&mut self, name: &'static str, value: &str) -> Result<(), String> {
        let old = self.settings.clone();
        self.settings.set(name, value)?;
        let (s, ws) = (&self.settings, &mut self.water_settings);
        let applied = match name {
            // Read where they are used, each frame.
            "useContourLines" | "contourLineSpacing" | "waterOpacity" | "waterColor" | "waterReflectionColor" | "waterLook" | "showRemoteViewers" => Ok(()),
            "heightColorMap" | "heightMapPlane" => self.load_color_map(),
            "waterSolver" => {
                ws.water_solver = s.water_solver;
                if let Some(old_w) = self.water.take() {
                    old_w.delete(&self.gl);
                    match Water::new(&self.gl, &self.shaders, ws, &self.layout, self.snow_line_range) {
                        Ok(mut w) => {
                            w.attenuation = (1.0 - s.water_attenuation) as f32;
                            w.water_deposit = s.evaporation_rate as f32 + self.deposit_keys.iter().flatten().sum::<f32>();
                            w.set_snow_line(s.snow_line, self.snow_line_range);
                            w.snow_melt = water::clamp(s.snow_melt, 0.0, self.snow_melt_max) as f32;
                            self.water = Some(w);
                            self.sand_changed = true;
                            Ok(())
                        }
                        Err(e) => Err(e),
                    }
                } else {
                    Ok(())
                }
            }
            "waterSpeed" => Ok(ws.water_speed = s.water_speed),
            "waterMaxSteps" => Ok(ws.water_max_steps = s.water_max_steps),
            "rainStrength" => Ok(ws.rain_strength = s.rain_strength as f32),
            "rainRadius" => Ok(ws.rain_radius = s.rain_radius),
            "globalWaterAddRate" => Ok(ws.global_water_add_rate = s.global_water_add_rate as f32),
            "globalWaterDrainRate" => Ok(ws.global_water_drain_rate = s.global_water_drain_rate as f32),
            "waterAttenuation" | "evaporationRate" | "snowLine" | "snowMelt" => {
                // Water-table values; without a water table there is nothing to change, as in the C++ program.
                if let Some(w) = self.water.as_mut() {
                    match name {
                        "waterAttenuation" => w.attenuation = (1.0 - s.water_attenuation) as f32,
                        // Rain and drain keys held now keep their share; they take it back on release.
                        "evaporationRate" => w.water_deposit = s.evaporation_rate as f32 + self.deposit_keys.iter().flatten().sum::<f32>(),
                        "snowLine" => w.set_snow_line(s.snow_line, self.snow_line_range),
                        _ => w.snow_melt = water::clamp(s.snow_melt, 0.0, self.snow_melt_max) as f32,
                    }
                }
                Ok(())
            }
            _ => Err(format!("{name} is read at start: change it in sandbox.toml and start the sandbox again")),
        };
        if applied.is_err() {
            self.settings = old;
        } else if name == "heightColorMap" {
            self.color_map_index = self.color_maps.iter().position(|n| *n == self.settings.height_color_map).unwrap_or(self.color_map_index);
        }
        applied
    }

    /// Runs one command (script or control port) and returns its answer line.
    fn execute(&mut self, cmd: Command) -> String {
        let mut queue = |kind: DumpKind, file: String| {
            self.pending_dumps.push((kind, PathBuf::from(file)));
            "ok".to_string()
        };
        match cmd {
            Command::Screenshot(f) => queue(DumpKind::Screenshot, f),
            Command::DumpFiltered(f) => queue(DumpKind::Filtered, f),
            Command::DumpWater(f) => queue(DumpKind::Water, f),
            Command::Set { name, value } => match self.set(name, &value) {
                Ok(()) => "ok".into(),
                Err(e) => format!("error {e}"),
            },
            Command::Get(name) => self.settings.get(name).unwrap_or_else(|e| format!("error {e}")),
            Command::AddWater(r) => {
                self.global_water_rate = water::add_rate(self.global_water_rate, r as f32);
                "ok".into()
            }
            Command::AddWaterGentle(r) => {
                self.global_water_rate = water::add_rate(self.global_water_rate, r as f32 * 0.5);
                "ok".into()
            }
            Command::WaterClear => {
                if let Some(w) = self.water.as_mut() {
                    w.request_clear();
                }
                "ok".into()
            }
            Command::Ping(word) => word.map_or("pong".into(), |w| format!("pong {w}")),
            Command::World(name) => self.show_world_named(&name).map_or_else(|e| format!("error {e}"), |_| "ok".into()),
            Command::StepWorld(d) => self.step_world(d).map_or_else(|e| format!("error {e}"), |_| "ok".into()),
            Command::Quit => {
                self.quit = true;
                "ok".into()
            }
        }
    }

    /// The rain and drain keys (GlobalWaterTool): while held, add `globalWaterAddRate` or remove
    /// `globalWaterDrainRate` cm/s everywhere. Rain and dry at the pointer (LocalWaterTool).
    fn water_key(&mut self, key: usize, pressed: bool) {
        match key {
            0 | 1 => {
                let amount = match (pressed, self.deposit_keys[key]) {
                    (true, None) => [self.water_settings.global_water_add_rate, -self.water_settings.global_water_drain_rate][key],
                    (false, Some(a)) => -a,
                    _ => return,
                };
                self.deposit_keys[key] = pressed.then_some(amount);
                if let Some(w) = self.water.as_mut() {
                    w.water_deposit += amount;
                }
            }
            _ => self.rain_keys[key - 2] = pressed,
        }
    }

    /// Lets go of every held water key and mouse button, for when the window loses the keyboard.
    fn release_water_keys(&mut self) {
        for k in 0..4 {
            self.water_key(k, false);
        }
        self.sculpt_buttons = [false; 2];
    }

    /// The rain disc under the pointer while a pointer key is held: `adding / waterSpeed` cm/s (LocalWaterTool::addWater).
    fn pointer_rain(&self) -> Option<Rain> {
        if !self.rain_keys.contains(&true) {
            return None;
        }
        let center = water::pointer_on_plane(&self.projection, &self.layout.base_plane, self.viewport, self.pointer?)?;
        let ws = &self.water_settings;
        let adding = ws.rain_strength * (f32::from(u8::from(self.rain_keys[0])) - f32::from(u8::from(self.rain_keys[1])));
        Some(Rain { center, radius: ws.rain_radius, strength: (adding as f64 / ws.water_speed) as f32 })
    }

    /// One frame, in the fixed order of the shell scope: new depth, commands, water, drawing.
    fn frame(&mut self, requests: &mut Vec<Request>) -> Result<bool, String> {
        self.frame += 1;
        let fresh = match &mut self.feed {
            Feed::Lockstep { file, filter, valid } => match file.reader.next_frame_into(&mut self.raw_scratch).map_err(|e| e.to_string())? {
                Some(_) => {
                    mark_no_reading(&mut self.raw_scratch, *valid);
                    let processed = filter.process(&self.raw_scratch);
                    if !self.depth_uploaded || !same_bits(processed, &self.last_depth) {
                        self.last_depth.copy_from_slice(processed);
                        true
                    } else {
                        false
                    }
                }
                None => {
                    log::warn(&format!("Depth stream ended before frame {}; stopping", self.frame));
                    return Ok(false);
                }
            },
            Feed::SyntheticLockstep { generator, filter, valid } => {
                generator.next_frame_into(&mut self.raw_scratch);
                mark_no_reading(&mut self.raw_scratch, *valid);
                let processed = filter.process(&self.raw_scratch);
                if !self.depth_uploaded || !same_bits(processed, &self.last_depth) {
                    self.last_depth.copy_from_slice(processed);
                    true
                } else {
                    false
                }
            }
            Feed::Live { filter, .. } => {
                if filter.take_new_into(&mut self.depth_scratch)
                    && (!self.depth_uploaded || !same_bits(&self.depth_scratch, &self.last_depth))
                {
                    std::mem::swap(&mut self.last_depth, &mut self.depth_scratch);
                    true
                } else {
                    false
                }
            }
        };
        let held = f64::from(u8::from(self.sculpt_buttons[0])) - f64::from(u8::from(self.sculpt_buttons[1]));
        let at = self.pointer.filter(|_| held != 0.0).and_then(|p| water::pointer_on_plane(&self.projection, &self.layout.base_plane, self.viewport, p));
        // At most a tenth of a second at once, so a stalled frame does not throw up a mountain.
        let dt = self.fixed_step.unwrap_or_else(|| self.last_frame.map_or(0.0, |t| t.elapsed().as_secs_f64())).min(0.1);
        if let (Some(s), Some(at)) = (self.sculpt.as_mut(), at) {
            s.dab(at, held, dt, self.last_depth.len());
        }
        let sculpted = self.sculpt.as_mut().is_some_and(|s| std::mem::take(&mut s.changed));
        if fresh || sculpted {
            match self.sculpt.as_ref().filter(|s| s.active()) {
                Some(s) => {
                    s.apply_into(&self.last_depth, &mut self.sculpt_scratch);
                    self.terrain.set_depth_image(&self.gl, &self.sculpt_scratch);
                }
                None => self.terrain.set_depth_image(&self.gl, &self.last_depth),
            }
            self.depth_uploaded = true;
            self.sand_changed = true;
            if let Some(rb) = self.remote_readback.as_mut() {
                rb.mark_sand_changed();
            }
        }
        if let Some(lines) = self.script.remove(&self.frame) {
            for l in lines {
                let answer = match control::parse(&l) {
                    Ok(cmd) => self.execute(cmd),
                    Err(answer) => answer,
                };
                if answer.starts_with("error") {
                    log::warn(&format!("Script frame {}: {l}: {answer}", self.frame));
                }
            }
        }
        for (mut cmd, reply) in requests.drain(..) {
            let answer = match cmd.file_mut().map(|f| port_file(&self.settings_dir, f)) {
                Some(Err(e)) => format!("error {e}"),
                _ => self.execute(cmd),
            };
            let _ = reply.send(answer);
        }
        let now = Instant::now();
        // Clamp live frame deltas to avoid spiral-of-death or giant surges after a stall or sleep.
        let frame_time = self.last_frame.map_or(0.0, |t| now.duration_since(t).as_secs_f64()).min(0.1);
        let wall_ms = self.last_frame.map_or(0.0, |t| now.duration_since(t).as_secs_f64() * 1000.0);
        self.last_frame = Some(now);
        let ws = &self.water_settings;
        let rain = self.pointer_rain().filter(|r| r.strength.is_finite() && r.strength != 0.0);
        let sync_cfl = self.fixed_step.is_some() && self.bench.is_none();
        if let Some(b) = self.bench.as_mut() {
            b.water.begin(&self.gl);
        }
        if let Some(water) = &mut self.water {
            // Sandbox::addGlobalWater runs only while the simulation does.
            let global = if ws.water_speed > 0.0 { self.global_water_rate / ws.water_speed as f32 } else { 0.0 };
            let total = (self.fixed_step.unwrap_or(frame_time) * ws.water_speed) as f32;
            let sand_changed = std::mem::take(&mut self.sand_changed);
            water.run_frame(&self.gl, &self.terrain, sand_changed, total, ws.water_max_steps, &Adders { global, rain }, sync_cfl);
        }
        if let Some(b) = self.bench.as_mut() {
            b.water.end(&self.gl);
        }
        unsafe {
            self.gl.viewport(0, 0, self.viewport.0 as i32, self.viewport.1 as i32);
            self.gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
        }
        // Into the shaders as 32-bit floats, which lose the fractions of a second after days: one jump every 4.5 hours.
        let time = self.app_time() % 16384.0;
        let any_layer = self.layer_gpu.is_some() && self.layers.iter().any(|l| l.on && l.opacity > 0.0);
        if let Some(b) = self.bench.as_mut() {
            b.layers.begin(&self.gl);
        }
        let layer_look = match self.layer_gpu.as_mut() {
            Some(g) if any_layer || self.had_active_layers => {
                let dirs = &self.animation_dirs;
                let find = |name: &str| world::named_files(dirs, "fs").into_iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, p)| p);
                let water = self.water.as_ref().filter(|w| w.should_render_surface()).map(|w| {
                    let (quantity, momentum, bathymetry) = w.grids();
                    WaterGrids { quantity, momentum, bathymetry, size: w.size() }
                });
                let (look, errors) = g.render(&self.gl, &self.terrain, water, &self.layers, time, self.terrain.color_range(), find);
                // Every frame has them; the log gets them when they change.
                if errors != self.layer_errors {
                    errors.iter().for_each(|e| log::warn(e));
                    self.layer_errors = errors;
                }
                self.had_active_layers = any_layer;
                look
            }
            _ => None,
        };
        if let Some(b) = self.bench.as_mut() {
            b.layers.end(&self.gl);
        }
        if any_layer {
            unsafe {
                self.gl.viewport(0, 0, self.viewport.0 as i32, self.viewport.1 as i32);
            }
        }
        let s = &self.settings;
        let contour = s.use_contour_lines.then(|| 1.0 / s.contour_line_spacing as f32);
        let (opacity, time) = (s.water_opacity as f32, time as f32);
        let rgb = |c: [f64; 3]| c.map(|x| x as f32);
        let (color, reflection_color) = (rgb(s.water_color), rgb(s.water_reflection_color));
        let water_mode = if self.water_settings.cpp_edge_walls { WaterLookMode::Classic } else { s.water_look };
        let look = self
            .water
            .as_mut()
            .filter(|w| w.should_render_surface())
            .map(|w| WaterLook { color, reflection_color, ..w.look(&self.gl, opacity, time, water_mode) });
        if let Some(b) = self.bench.as_mut() {
            b.terrain.begin(&self.gl);
        }
        self.terrain.draw(&self.gl, self.viewport, &self.projection, contour, look.as_ref(), layer_look.as_ref())?;
        if let Some(b) = self.bench.as_mut() {
            b.terrain.end(&self.gl);
        }
        if let Some(b) = self.bench.as_mut() {
            let w_ms = b.water.last_ms(&self.gl);
            let l_ms = b.layers.last_ms(&self.gl);
            let t_ms = b.terrain.last_ms(&self.gl);
            let st = self.water.as_ref().map_or_else(Default::default, Water::stats);
            if self.frame > 2 {
                b.frames += 1;
                b.sum_frame_ms += wall_ms;
                b.sum_water_ms += w_ms;
                b.sum_layers_ms += l_ms;
                b.sum_terrain_ms += t_ms;
                b.sum_steps += st.steps as u64;
            }
            if self.frame % 30 == 0 {
                eprintln!(
                    "BENCH frame={} ms={:.2} water_gpu={:.3} terrain_gpu={:.3} layers_gpu={:.3} backend={} steps={} tiles={}/{} sleep={}",
                    self.frame, wall_ms, w_ms, t_ms, l_ms, st.backend, st.steps, st.active_tiles, st.total_tiles, u8::from(st.sleeping)
                );
            }
        }
        if let (Some(w), Some(rain)) = (&self.water, rain) {
            w.draw_marker(&self.gl, &self.projection, rain.center, rain.radius);
        }
        if self.settings.show_remote_viewers {
            if let (Some(server), Some(w)) = (&self.remote_server, &self.water) {
                for v in server.viewer_poses() {
                    let center = w.grid_to_camera([v.pos[0], v.pos[1]]);
                    w.draw_marker(&self.gl, &self.projection, center, 4.0);
                }
            }
        }
        let app_time_ms = (self.app_time() * 1000.0) as u64;
        if let Some(server) = self.remote_server.as_mut() {
            let (cmin, cmax) = self.terrain.color_range();
            let look_key = (
                self.terrain.color_map_version(),
                s.use_contour_lines,
                s.contour_line_spacing.to_bits() as u32,
                s.water_opacity.to_bits() as u32,
                s.water_color.map(f64::to_bits),
                s.water_reflection_color.map(f64::to_bits),
                cmin.to_bits(),
                cmax.to_bits(),
            );
            if self.remote_look_key != Some(look_key) {
                let rgb = |c: [f64; 3]| c.map(|x| x as f32);
                server.update_look(&LookState {
                    use_contour_lines: s.use_contour_lines,
                    contour_spacing: s.contour_line_spacing as f32,
                    water_opacity: s.water_opacity as f32,
                    water_color: rgb(s.water_color),
                    water_reflection_color: rgb(s.water_reflection_color),
                    color_min: cmin as f32,
                    color_max: cmax as f32,
                    lut_rgb: self.terrain.color_lut_rgb().to_vec(),
                });
                self.remote_look_key = Some(look_key);
            }
            let force_sync = self.fixed_step.is_some();
            if server.should_capture(force_sync) {
                if let Some(w) = self.water.as_mut() {
                    w.ensure_bathymetry(&self.gl, &self.terrain);
                }
                if let Some(rb) = self.remote_readback.as_mut() {
                    if let Some(captured) = rb.capture(&self.gl, &self.terrain, self.water.as_ref(), force_sync) {
                        server.submit_grids(RawGridUpdate {
                            app_time_ms,
                            bathymetry: captured.bathymetry,
                            water_level: captured.water_level,
                            snow_height: captured.snow_height,
                            has_water: captured.has_water,
                            has_snow: captured.has_snow,
                        });
                    }
                }
            }
        }
        self.write_dumps();
        Ok(!self.quit && self.frames.is_none_or(|n| self.frame < n))
    }

    /// The window got a new size: X11 makes a window full screen only once it shows, and a projector can change mode.
    fn resize(&mut self, viewport: (usize, usize)) {
        if viewport == self.viewport || viewport.0 == 0 || viewport.1 == 0 {
            return;
        }
        log::info(&format!("Window {}x{}", viewport.0, viewport.1));
        if let Some(text) = &self.window_text {
            let old = window_mismatch(text, self.viewport);
            self.notices.retain(|n| Some(n) != old.as_ref());
            let new = window_mismatch(text, viewport);
            new.iter().for_each(|n| log::warn(n));
            self.notices.extend(new);
        }
        if let Some(elevation) = self.top_down {
            self.projection = top_down_view(&self.layout, elevation, viewport.0 as f64 / viewport.1 as f64);
        }
        self.viewport = viewport;
    }

    /// Writes the screenshots and dumps of this frame. One that cannot be written is logged and the sandbox goes on;
    /// the runs that need the files (tests, comparisons) check that they are there.
    fn write_dumps(&mut self) {
        if self.pending_dumps.is_empty() && !self.screenshots.iter().any(|(f, _)| *f == self.frame) {
            return;
        }
        let mut dumps = std::mem::take(&mut self.pending_dumps);
        for (f, p) in &self.screenshots {
            if *f == self.frame {
                dumps.push((DumpKind::Screenshot, p.clone()));
            }
        }
        for (kind, path) in dumps {
            let written = match kind {
                DumpKind::Screenshot => {
                    let (w, h) = self.viewport;
                    Picture { width: w, height: h, rgb: crate::gl::read_window_rgb(&self.gl, w, h) }.write_png(&path)
                }
                DumpKind::Water => match self.water.as_mut() {
                    Some(w) => {
                        w.ensure_bathymetry(&self.gl, &self.terrain);
                        let (ww, wh) = w.size();
                        dump::write(&path, "water", ww, wh, self.frame, &w.read_levels(&self.gl)).map_err(|e| e.to_string())
                    }
                    None => Err("no water in this run".into()),
                },
                DumpKind::Filtered => {
                    let (w, h) = self.depth_size;
                    dump::write(&path, "filtered", w, h, self.frame, &self.last_depth).map_err(|e| e.to_string())
                }
            };
            if let Err(e) = written {
                log::warn(&format!("Cannot write {}: {e}", path.display()));
            }
        }
    }

    /// Stops the camera and frees GL objects owned by the sandbox (caller keeps the GL context current).
    fn stop(&mut self) {
        if let Feed::Live { source, .. } = &mut self.feed {
            source.stop();
        }
        self.remote_server.take();
        if let Some(b) = self.bench.take() {
            b.delete(&self.gl);
        }
        if let Some(rb) = self.remote_readback.take() {
            rb.delete(&self.gl);
        }
        if let Some(w) = self.water.take() {
            w.delete(&self.gl);
        }
        if let Some(mut l) = self.layer_gpu.take() {
            l.delete(&self.gl);
        }
        self.terrain.delete(&self.gl);
    }
}

/// Dropped in this order: the window goes last, after the GL surface on it.
struct Win {
    /// Created lazily only when notices, a start error, or the overlay editor must be drawn.
    egui: Option<egui_glow::EguiGlow>,
    gl: Arc<glow::Context>,
    /// The GL configuration, for the editor's window.
    config: Config,
    srgb: bool,
    surface: Surface<WindowSurface>,
    /// The sandbox's swap interval, set again after the editor draws: some drivers keep one per context.
    interval: SwapInterval,
    context: PossiblyCurrentContext,
    window: Window,
}

struct App {
    opts: Options,
    settings: Settings,
    port: Option<ControlPort>,
    requests: Vec<Request>,
    win: Option<Win>,
    sandbox: Option<Sandbox>,
    /// Something that stopped the start, shown in the window until Esc.
    message: Option<String>,
    /// The error `run` returns, for test runs and for failures while running.
    error: Option<String>,
    last_move: Instant,
    pointer_hidden: bool,
    /// Shown with the sandbox's notices once it runs: the settings file's problems, a missing projector screen.
    start_notices: Vec<String>,
    editor: Option<editor::Editor>,
    /// Controllers and arcade buttons; none in test runs.
    pads: Option<Pads>,
}

/// The start error's window, in points; its height follows the message.
const MESSAGE_WIDTH: f32 = 900.0;

impl App {
    fn open_window(&mut self, el: &ActiveEventLoop) -> Result<Win, String> {
        let mut attrs = Window::default_attributes().with_title("AR Sandbox TC");
        if std::env::var("SARNDBOX_HIDDEN").as_deref() == Ok("1") {
            attrs = attrs.with_visible(false);
        }
        match (self.opts.window, &self.message) {
            (_, Some(_)) => attrs = attrs.with_inner_size(winit::dpi::LogicalSize::new(MESSAGE_WIDTH, 300.0)),
            (Some((w, h)), _) => attrs = attrs.with_inner_size(winit::dpi::PhysicalSize::new(w, h)).with_resizable(false),
            (None, _) => {
                // --display, else the projector's screen as the settings or the set-up name it, else the main screen.
                let saved = || std::fs::read_to_string(self.opts.settings_dir().join(SCREEN_FILE)).ok().map(|s| s.trim().to_string());
                let name = self.settings.projector_screen.clone().or_else(saved).filter(|n| !n.is_empty());
                let find = |n: &str| el.available_monitors().find(|m| m.name().as_deref() == Some(n));
                let monitor = match (&self.opts.display, name) {
                    (Some(d), _) => Some(find(d).ok_or_else(|| format!("There is no screen called {d}."))?),
                    (None, Some(n)) => find(&n).or_else(|| {
                        let n = format!("The projector's screen {n} is not connected: showing on the main screen.");
                        log::warn(&n);
                        self.start_notices.push(n);
                        el.primary_monitor()
                    }),
                    (None, None) => el.primary_monitor(),
                };
                attrs = attrs.with_fullscreen(Some(Fullscreen::Borderless(monitor)));
            }
        }
        // Gamma-corrected colours (Vrui's useGammaCorrection) when the setting and the screen allow them.
        let want_srgb = self.settings.color_mode != ColorMode::Plain;
        let template = ConfigTemplateBuilder::new().with_depth_size(24).with_alpha_size(0);
        let (window, config) = DisplayBuilder::new()
            .with_window_attributes(Some(attrs))
            .build(el, template, |configs| configs.reduce(|a, b| if b.srgb_capable() == want_srgb && a.srgb_capable() != want_srgb { b } else { a }).expect("a GL config"))
            .map_err(|e| format!("This PC's graphics cannot open an OpenGL window: {e}"))?;
        let window = window.ok_or("The window could not be created.")?;
        let mut srgb = want_srgb && config.srgb_capable();
        let raw = window.window_handle().map_err(|e| e.to_string())?.as_raw();
        let display = config.display();
        // Request the highest available core profile (4.6 -> 4.5 -> 4.3 -> 3.3) so compute shaders activate on GL 4.3+ GPUs.
        let mut not_current = None;
        let mut last_err = String::new();
        for (major, minor) in [(4, 6), (4, 5), (4, 3), (3, 3)] {
            let ctx_attrs = ContextAttributesBuilder::new()
                .with_profile(GlProfile::Core)
                .with_context_api(ContextApi::OpenGl(Some(Version::new(major, minor))))
                .build(Some(raw));
            match unsafe { display.create_context(&config, &ctx_attrs) } {
                Ok(c) => {
                    not_current = Some(c);
                    break;
                }
                Err(e) => last_err = e.to_string(),
            }
        }
        let not_current = not_current.ok_or_else(|| format!("This PC's graphics do not offer OpenGL 3.3: {last_err}"))?;
        let surface_for = |srgb: bool| {
            let attrs = window.build_surface_attributes(SurfaceAttributesBuilder::new().with_srgb(Some(srgb))).map_err(|e| e.to_string())?;
            unsafe { display.create_window_surface(&config, &attrs) }.map_err(|e| format!("OpenGL cannot draw into the window: {e}"))
        };
        // Some drivers offer gamma-corrected configs but refuse such a window (Mesa on Wayland): plain colours then.
        let surface = match surface_for(srgb) {
            Err(_) if srgb => {
                srgb = false;
                surface_for(false)?
            }
            r => r?,
        };
        if self.settings.color_mode == ColorMode::Srgb && !srgb {
            log::warn("colorMode is srgb, but this screen offers no gamma-corrected colours: plain colours are used.");
        }
        let context = not_current.make_current(&surface).map_err(|e| format!("OpenGL cannot start on the window: {e}"))?;
        let interval = if self.opts.fixed_step.is_some() { SwapInterval::DontWait } else { SwapInterval::Wait(NonZeroU32::MIN) };
        if let Err(e) = surface.set_swap_interval(&context, interval) {
            log::warn(&format!("Cannot set the swap interval: {e}"));
        }
        let gl = Arc::new(unsafe { glow::Context::from_loader_function_cstr(|s| display.get_proc_address(s)) });
        if srgb {
            unsafe { gl.enable(glow::FRAMEBUFFER_SRGB) };
        }
        let line = unsafe {
            format!(
                "GLINFO vendor={} renderer={} version={} srgb={}",
                gl.get_parameter_string(glow::VENDOR),
                gl.get_parameter_string(glow::RENDERER),
                gl.get_parameter_string(glow::VERSION),
                u8::from(gl.is_enabled(glow::FRAMEBUFFER_SRGB))
            )
        };
        say(&line);
        Ok(Win { egui: None, gl, config, srgb, surface, interval, context, window })
    }

    fn start(&mut self, el: &ActiveEventLoop) -> Result<(), String> {
        let win = self.open_window(el)?;
        if self.message.is_none() {
            let size = win.window.inner_size();
            match Sandbox::new(win.gl.clone(), &self.opts, self.settings.clone(), (size.width as usize, size.height as usize)) {
                Ok(mut s) => {
                    if let Some(w) = s.settings.world.clone() {
                        if let Err(e) = s.show_world_named(&w) {
                            log::warn(&e);
                            s.notices.push(format!("The world {w} cannot be shown: {e}."));
                        }
                    }
                    s.notices.append(&mut self.start_notices);
                    self.sandbox = Some(s);
                }
                Err(e) if self.opts.test_run() => return Err(e),
                Err(e) => {
                    log::warn(&e);
                    self.message = Some(e);
                }
            }
        }
        self.win = Some(win);
        if self.opts.editor {
            self.toggle_editor(el);
        }
        Ok(())
    }

    /// Opens the look editor, or closes it when it is open.
    fn toggle_editor(&mut self, el: &ActiveEventLoop) {
        if let Some(ed) = self.editor.take() {
            ed.close();
            return;
        }
        let (Some(win), Some(s)) = (&self.win, &self.sandbox) else { return };
        match editor::Editor::open(el, win, s) {
            Ok(ed) => {
                say("EDITOR open");
                self.editor = Some(ed);
            }
            Err(e) => log::warn(&e),
        }
    }

    /// The notices over the sand, or the start error filling the window, and the editor when it is over the sand, drawn
    /// with egui on top of the frame.
    fn overlay(&mut self, el: &ActiveEventLoop) {
        let Some(win) = self.win.as_mut() else { return };
        let mut sandbox = self.sandbox.as_mut();
        let mut editor = self.editor.as_mut().filter(|e| e.over_sand());
        if self.message.is_none() && sandbox.as_ref().is_none_or(|s| s.notices.is_empty()) && editor.is_none() {
            return;
        }
        let egui = win.egui.get_or_insert_with(|| egui_glow::EguiGlow::new(el, win.gl.clone(), None, Some(win.window.scale_factor() as f32), false));
        let text = |s: &str, size: f32| egui::RichText::new(s).size(size).color(egui::Color32::WHITE);
        let message = self.message.as_deref();
        let (mut open, mut used) = (true, 0.0);
        egui.run(&win.window, |ui| {
            let notices = sandbox.as_deref().map_or(&[][..], |s| &s.notices[..]);
            if message.is_some() || !notices.is_empty() {
                let frame = egui::Frame::new().fill(egui::Color32::from_black_alpha(210)).inner_margin(16.0);
                used = frame
                    .show(ui, |ui| match message {
                        Some(m) => {
                            ui.label(text(m, 22.0));
                            ui.add_space(12.0);
                            ui.label(text("Press Esc to close. The log has the details.", 16.0));
                        }
                        None => {
                            for n in notices {
                                ui.label(text(n, 20.0));
                            }
                        }
                    })
                    .response
                    .rect
                    .height();
            }
            if let (Some(e), Some(s)) = (editor.as_deref_mut(), sandbox.as_deref_mut()) {
                open = e.draw_over_sand(ui, s);
            }
        });
        // The start error's window takes the message's height.
        let now = win.window.inner_size().to_logical::<f32>(win.window.scale_factor()).height;
        if message.is_some() && used > 0.0 && (used.ceil() - now).abs() > 1.0 {
            let _ = win.window.request_inner_size(winit::dpi::LogicalSize::new(MESSAGE_WIDTH, used.ceil()));
        }
        // egui paints its own sRGB colours; the sandbox's state is set back for the next frame.
        unsafe { win.gl.disable(glow::FRAMEBUFFER_SRGB) };
        egui.paint(&win.window);
        unsafe {
            if win.srgb {
                win.gl.enable(glow::FRAMEBUFFER_SRGB);
            }
            win.gl.disable(glow::BLEND);
            win.gl.disable(glow::SCISSOR_TEST);
            win.gl.enable(glow::DEPTH_TEST);
        }
        if !open {
            if let Some(ed) = self.editor.take() {
                ed.close();
            }
        }
    }

    fn redraw(&mut self, el: &ActiveEventLoop) {
        self.requests.clear();
        if let Some(p) = &self.port {
            self.requests.extend(p.pending());
        }
        if let Some(s) = self.sandbox.as_mut() {
            match s.frame(&mut self.requests) {
                Ok(true) => {}
                Ok(false) => el.exit(),
                Err(e) => {
                    self.error = Some(e);
                    el.exit();
                }
            }
        } else {
            for (_, reply) in self.requests.drain(..) {
                let _ = reply.send("error the sandbox did not start".into());
            }
            if let Some(win) = &self.win {
                unsafe {
                    win.gl.clear_color(0.0, 0.0, 0.0, 1.0);
                    win.gl.clear(glow::COLOR_BUFFER_BIT);
                }
            }
        }
        self.overlay(el);
        if let Some(win) = &self.win {
            if let Err(e) = win.surface.swap_buffers(&win.context) {
                log::warn(&format!("Cannot show the frame: {e}"));
            }
        }
        if let (Some(ed), Some(win), Some(s)) = (self.editor.as_mut(), &self.win, self.sandbox.as_mut()) {
            ed.draw(win, s);
        }
    }
}

impl App {
    /// A key, mouse button or controller button pressed or let go: for the editor when it waits for one to bind,
    /// else what the control settings bind it to.
    fn input(&mut self, el: &ActiveEventLoop, name: &str, pressed: bool) {
        if let (true, Some(ed), Some(s)) = (pressed, self.editor.as_mut(), self.sandbox.as_mut()) {
            if ed.capture(name, s) {
                return;
            }
        }
        let Some(s) = self.sandbox.as_mut() else {
            if pressed && name == "Escape" {
                el.exit();
            }
            return;
        };
        match key_action(&s.settings, name) {
            Some(KeyAction::Quit) if pressed => el.exit(),
            Some(KeyAction::ColorMap(d)) if pressed => s.step_color_map(d),
            Some(KeyAction::World(d)) if pressed => {
                if let Err(e) = s.step_world(d) {
                    log::warn(&e);
                }
            }
            Some(KeyAction::Editor) if pressed => self.toggle_editor(el),
            Some(KeyAction::Water(k)) => s.water_key(k, pressed),
            Some(KeyAction::Sculpt(k)) => s.sculpt_buttons[k] = pressed,
            _ => {}
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.win.is_none() {
            if let Err(e) = self.start(el) {
                self.error = Some(e);
                el.exit();
            }
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(win) = self.win.as_mut() else { return };
        if let Some(ed) = self.editor.as_mut() {
            if ed.window_id() == Some(id) {
                let (close, consumed) = ed.event(win, &event);
                if close {
                    self.editor.take().expect("open").close();
                }
                // Keys the editor's own window does not take (no text box has them) work there as on the sand.
                if let WindowEvent::KeyboardInput { event, .. } = &event {
                    let pressed = event.state == ElementState::Pressed;
                    if let Some(name) = key_name(&event.logical_key).filter(|_| !event.repeat && !(pressed && consumed)) {
                        self.input(el, &name, pressed);
                    }
                }
                return;
            }
            // Over the sand, the editor takes the presses meant for it: clicks on it, keys while a text box has them.
            // Releases always reach the sandbox too, so no key or button stays held.
            if ed.over_sand() && !matches!(&event, WindowEvent::RedrawRequested) {
                let egui = win.egui.get_or_insert_with(|| egui_glow::EguiGlow::new(el, win.gl.clone(), None, Some(win.window.scale_factor() as f32), false));
                let consumed = egui.on_window_event(&win.window, &event).consumed;
                // A click is judged where the pointer is now: egui knows it only from its last frame.
                let c = &egui.egui_ctx;
                let at = self.sandbox.as_ref().and_then(|s| s.pointer).map(|p| egui::pos2(p.0 as f32, p.1 as f32) / c.pixels_per_point());
                let on_editor = at.and_then(|p| c.layer_id_at(p)).is_some_and(|l| l.order != egui::Order::Background);
                let taken = match &event {
                    WindowEvent::MouseInput { state: ElementState::Pressed, .. } => on_editor,
                    WindowEvent::KeyboardInput { event, .. } => event.state == ElementState::Pressed && consumed,
                    _ => false,
                };
                if taken {
                    return;
                }
            }
        }
        match event {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::KeyboardInput { event, .. } if !event.repeat => {
                if let Some(name) = key_name(&event.logical_key) {
                    self.input(el, &name, event.state == ElementState::Pressed);
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.last_move = Instant::now();
                if self.pointer_hidden {
                    win.window.set_cursor_visible(true);
                    self.pointer_hidden = false;
                }
                if let Some(s) = self.sandbox.as_mut() {
                    s.pointer = Some((position.x, position.y));
                }
            }
            WindowEvent::MouseInput { state, button, .. } => self.input(el, &mouse_name(button), state == ElementState::Pressed),
            WindowEvent::CursorLeft { .. } => {
                if let Some(s) = self.sandbox.as_mut() {
                    s.pointer = None;
                }
            }
            WindowEvent::Focused(false) => {
                if let Some(s) = self.sandbox.as_mut() {
                    s.release_water_keys();
                }
            }
            WindowEvent::Resized(size) => {
                if let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) {
                    win.surface.resize(&win.context, w, h);
                    if let Some(s) = self.sandbox.as_mut() {
                        s.resize((size.width as usize, size.height as usize));
                    }
                }
            }
            WindowEvent::RedrawRequested => self.redraw(el),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        // Do not burn CPU polling controllers or redrawing a static start-error window waiting for Esc.
        if self.win.is_none() || self.sandbox.is_none() {
            return;
        }
        for (name, pressed) in self.pads.as_mut().map(Pads::events).unwrap_or_default() {
            self.input(el, &name, pressed);
        }
        let Some(win) = &self.win else { return };
        let idle = self.last_move.elapsed().as_secs_f64() > self.settings.pointer_hide_seconds;
        if idle && !self.pointer_hidden && self.message.is_none() {
            win.window.set_cursor_visible(false);
            self.pointer_hidden = true;
        }
        win.window.request_redraw();
    }

    fn exiting(&mut self, _el: &ActiveEventLoop) {
        let current = self.win.as_ref().is_some_and(|w| w.context.make_current(&w.surface).is_ok());
        if let Some(ed) = self.editor.take() {
            if current {
                ed.close();
            }
        }
        if let Some(mut s) = self.sandbox.take() {
            if current {
                s.stop();
            } else if let Feed::Live { source, .. } = &mut s.feed {
                source.stop();
            }
        }
        if let Some(mut win) = self.win.take() {
            if current {
                if let Some(mut egui) = win.egui.take() {
                    egui.destroy();
                }
            }
        }
    }
}

/// A line on stdout for tests and scripts, and in the log. Not `println!`: that panics when nobody reads stdout.
fn say(line: &str) {
    use std::io::Write;
    let _ = writeln!(std::io::stdout(), "{line}");
    log::info(line);
}

/// Runs the sandbox until the quit key, the window closing, `quit` on the control port, or the end of `--frames`.
pub fn run(opts: Options) -> Result<(), String> {
    // Each already in the log; on screen too, as a whole file ignored for one typo looks like a change that did nothing.
    let (settings, start_notices) = settings::load(&opts.settings_file());
    // The control port is also the lock that keeps a second sandbox from starting. Test runs take any free port,
    // so they can run beside a sandbox in use; they print it for the test that talks to them.
    let port = ControlPort::start(if opts.test_run() { 0 } else { settings.control_port });
    let (port, message) = match port {
        Ok(p) => {
            say(&format!("CONTROLPORT {}", p.port()));
            (Some(p), None)
        }
        Err(e) if opts.test_run() => return Err(e),
        Err(e) => {
            log::warn(&e);
            (None, Some(e))
        }
    };
    let _screen = (!opts.test_run() && message.is_none()).then(platform::keep_screen_on);
    let el = EventLoop::new().map_err(|e| format!("Cannot open a window on this display: {e}"))?;
    let pads = (!opts.test_run()).then(Pads::start);
    let mut app = App { opts, settings, port, requests: Vec::new(), win: None, sandbox: None, message, error: None, last_move: Instant::now(), pointer_hidden: false, start_notices, editor: None, pads };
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

    #[test]
    fn keys_follow_the_settings() {
        let mut s = Settings::default();
        assert_eq!(key_action(&s, "Escape"), Some(KeyAction::Quit));
        assert_eq!(key_action(&s, "r"), Some(KeyAction::Water(2)));
        assert_eq!(key_action(&s, "4"), Some(KeyAction::ColorMap(1)));
        assert_eq!(key_action(&s, "x"), None);
        assert_eq!((key_action(&s, "MouseMiddle"), key_action(&s, "MouseLeft")), (Some(KeyAction::Editor), Some(KeyAction::Sculpt(0))));
        s.set("keyRain", "Space").unwrap();
        assert_eq!((key_action(&s, "Space"), key_action(&s, "1")), (Some(KeyAction::Water(0)), None));
        s.set("keyNextWorld", " PageDown ,Pad button 3, MouseForward").unwrap();
        assert_eq!(key_action(&s, "pad button 3"), Some(KeyAction::World(1)), "any of the list, case ignored");
        assert_eq!(key_action(&s, "MouseForward"), Some(KeyAction::World(1)));
        // Every action's setting exists, so the editor can show and save it.
        assert!(ACTIONS.iter().all(|(setting, ..)| s.get(setting).is_ok()));
        assert_eq!(key_name(&Key::Named(winit::keyboard::NamedKey::Space)).as_deref(), Some("Space"));
    }

    #[test]
    fn window_size_is_checked_against_the_set_up() {
        assert_eq!(window_mismatch("window 1600 1200\nscreen DP-2\n", (1600, 1200)), None);
        assert!(window_mismatch("window 1600 1200\n", (1920, 1080)).unwrap().contains("1600x1200 window, but this one is 1920x1080"));
        assert_eq!(window_mismatch("", (1920, 1080)), None);
        assert!(is_camera("kinect:1") && !is_camera("synthetic:maui") && !is_camera("File:x"));
        assert!(same_bits(&[1.0, 2.0, f32::NAN], &[1.0, 2.0, f32::NAN]));
        assert!(!same_bits(&[0.0], &[-0.0]));
        assert!(!same_bits(&[1.0], &[1.0, 2.0]));
    }

    #[test]
    fn top_down_view_handles_zero_aspect() {
        let layout = BoxLayout::parse("(0.0, 0.0, 1.0), -100.0\n(-50, -40, -100)\n(50, -40, -100)\n(-50, 40, -100)\n(50, 40, -100)\n").unwrap();
        let m = top_down_view(&layout, (-10.0, 20.0), 0.0);
        assert!(m.iter().flatten().all(|v| v.is_finite()));
    }
}
