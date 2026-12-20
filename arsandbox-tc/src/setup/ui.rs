// AR Sandbox TC: the set-up screens (part 5, set-up): which screen is the projector, the box, the projector.
// Copyright (C) 2026 the AR Sandbox TC authors. The box screens follow bin/arsandbox-calibrate of the fork
// https://github.com/r-spring/arsandbox, the projector screens CalibrateProjector.cpp of the AR Sandbox (Oliver
// Kreylos); both GPL 2 or later.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

// `Setup` is the set-up without a window: fed depth frames and the person's actions, it keeps what each screen
// shows. `draw` puts it on an egui page, and `run` opens the window that feeds both.

use super::boxfit::{self, Capture, Dot, Fit, Line, SEA_DEFAULT_CM, SEA_MAX_CM, SEA_MIN_CM};
use super::disk::{Background, Disk, DiskFinder, DISK_RADIUS, NUM_BACKGROUND_FRAMES};
use super::projector::{self, Calibration, TiePoint, GRID};
use crate::boxlayout::BoxLayout;
use crate::depth::file::FileSource;
use crate::depth::synth::SyntheticSource;
use crate::depth::{DepthSource, Intrinsics, PixelCorrection, RawFrame};
use crate::geom::{dist, dot, mag, Plane, Vec3};
use crate::gl::glow;
use crate::{dump, log};
use egui::{Align, Color32, Key, Layout, Pos2, Rect, RichText, Sense, Shape, Stroke, TextStyle, Ui, Vec2};
use glow::HasContext;
use glutin::config::{ConfigTemplateBuilder, GlConfig};
use glutin::context::{ContextApi, ContextAttributesBuilder, GlProfile, NotCurrentGlContext, PossiblyCurrentContext, Version};
use glutin::display::{GetGlDisplay, GlDisplay};
use glutin::surface::{GlSurface, Surface, SwapInterval, WindowSurface};
use glutin_winit::{DisplayBuilder, GlWindow};
use raw_window_handle::HasWindowHandle;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::monitor::MonitorHandle;
use winit::window::{Fullscreen, Window, WindowId};

pub const LAYOUT_FILE: &str = "BoxLayout.txt";
pub const MATRIX_FILE: &str = "ProjectorMatrix.dat";
pub const SCREEN_FILE: &str = "projector-screen.txt";
pub const WINDOW_FILE: &str = "projector-window.txt";
/// Frames averaged for the picture of the box: two seconds of a Kinect.
pub const BOX_FRAMES: usize = 60;
/// Holding the disc still this long records a point.
pub const HOLD_SECONDS: f64 = 2.0;
const HOLD_CM: f64 = 1.0; // the disc counts as still while its centre stays this close to where the hold began
const GAP_SECONDS: f64 = 0.5; // a hold survives frames without the disc this long: the finder misses some frames
const MOVE_CM: f64 = 5.0; // after a point, the next hold starts only once the disc has moved this far
/// The second round's disc must be at least this much higher than the first round's.
pub const RISE_CM: f64 = 10.0;
/// Points per round: the crosshair grid.
pub const ROUND: usize = GRID.0 * GRID.1;
const GOOD_PX: f64 = 3.0;
const USABLE_PX: f64 = 6.0;
const SHOW_HERE: Duration = Duration::from_secs(3);
const DOT_R: f32 = 16.0; // the box tool's HANDLE_R
const HIT_R: f32 = 34.0;
const RING: Color32 = Color32::from_rgb(255, 215, 0);
const RED: Color32 = Color32::from_rgb(0xb0, 0, 0);
const BIG: f32 = 30.0;

/// A connected screen as the window system reports it.
#[derive(Clone, Debug, PartialEq)]
pub struct Screen {
    pub name: String,
    pub size: (u32, u32),
    pub position: (i32, i32),
}

pub enum Step {
    Screen,
    Box(BoxStep),
    Projector(Box<ProjectorStep>),
}

pub enum BoxStep {
    Flatten,
    Capturing(Vec<RawFrame>),
    /// The capture's refusal: title and text.
    Refused([&'static str; 2]),
    Picture(Box<BoxPicture>),
    Saved(PathBuf),
}

/// The averaged picture of the box and the dots on it.
pub struct BoxPicture {
    pub cap: Capture,
    /// Shaded by height, top row first.
    pub image: egui::ColorImage,
    pub dots: [Dot; 4],
    pub fit: Option<Fit>,
    pub lines: Vec<Line>,
    /// The dots make a box that may be saved.
    pub ok: bool,
    pub sea: i32,
    pub turn: bool,
    /// The dot the arrow keys move.
    pub selected: usize,
    /// Which picture of this run it is, so the window knows when to upload a new one.
    pub shot: u64,
}

impl BoxPicture {
    /// Moves dot `i` to image position `to`, kept on the picture, and fits the sand for the dots where they are now.
    pub fn move_dot(&mut self, i: usize, to: Dot) {
        self.dots[i] = [to[0].clamp(0.0, self.cap.width as f64), to[1].clamp(0.0, self.cap.height as f64)];
        self.selected = i;
        self.fit = boxfit::fit_base_plane(&self.cap, &self.dots);
        self.check();
    }

    fn check(&mut self) {
        (self.lines, self.ok) = boxfit::check(&self.cap.projection, self.fit.as_ref(), &self.dots);
    }
}

/// The projector step: the empty box as background, then two rounds of the crosshair grid, then the result.
pub struct ProjectorStep {
    finder: DiskFinder,
    background: Background,
    /// Frames of the empty box taken; the background is complete at `NUM_BACKGROUND_FRAMES`.
    pub background_frames: u32,
    plane: Plane,
    /// The discs in the latest frame.
    pub discs: Vec<Disk>,
    /// One slot per crosshair: `ROUND` level with the sand, then `ROUND` higher.
    pub points: Vec<Option<TiePoint>>,
    history: Vec<usize>,
    hold: Vec<Vec3>,
    hold_times: (f64, f64),
    /// The centre of the point just recorded: no hold starts near it, so a disc left there is not taken twice.
    last: Option<Vec3>,
    /// The disc of the second round is not higher than the first round's.
    pub too_low: bool,
    /// The window size the points were recorded at.
    window: (u32, u32),
    pub result: Option<Calibration>,
    pub note: Option<String>,
    pub saved: bool,
}

impl ProjectorStep {
    /// The slot of the next point to record; None once every slot is filled.
    pub fn target(&self) -> Option<usize> {
        self.points.iter().position(Option::is_none)
    }

    fn height(&self, p: Vec3) -> f64 {
        (dot(self.plane.normal, p) - self.plane.offset) / mag(self.plane.normal)
    }

    /// The mean height of the first round's discs above the base plane.
    fn first_height(&self) -> Option<f64> {
        let h: Vec<f64> = self.points[..ROUND].iter().flatten().map(|tp| self.height(tp.camera)).collect();
        (!h.is_empty()).then(|| h.iter().sum::<f64>() / h.len() as f64)
    }

    /// Points made for a window of another size are wrong for this one.
    fn check_window(&mut self, window: (u32, u32)) {
        if window != self.window {
            if self.points.iter().any(Option::is_some) {
                self.forget(0..self.points.len());
                self.note = Some("The projector window changed size, so the points start again.".into());
                log::warn(&format!("projector set-up: window {:?} became {window:?}; points cleared", self.window));
            }
            self.window = window;
        }
    }

    fn forget(&mut self, slots: std::ops::Range<usize>) {
        for i in slots {
            self.points[i] = None;
        }
        self.history.retain(|i| self.points[*i].is_some());
        (self.result, self.saved, self.last) = (None, false, None);
        self.hold.clear();
    }

    /// Seconds the disc has been held still so far.
    pub fn held(&self) -> f64 {
        if self.hold.is_empty() { 0.0 } else { self.hold_times.1 - self.hold_times.0 }
    }

    fn frame(&mut self, frame: RawFrame, window: (u32, u32)) {
        let mut data = frame.data;
        if !self.background.process(&mut data) {
            self.background_frames += 1;
            return;
        }
        self.background_frames = NUM_BACKGROUND_FRAMES;
        self.check_window(window);
        self.discs = self.finder.find(&data);
        let Some(i) = self.target() else { return };
        let t = frame.time;
        if t - self.hold_times.1 > GAP_SECONDS {
            self.hold.clear();
        }
        self.too_low = false;
        let [disc] = self.discs[..] else { return };
        let c = disc.center;
        if let Some(last) = self.last {
            if dist(c, last) < MOVE_CM {
                return;
            }
            self.last = None;
        }
        if i >= ROUND && self.first_height().is_some_and(|h| (self.height(c) - h).abs() < RISE_CM) {
            self.too_low = true;
            self.hold.clear();
            return;
        }
        if self.hold.first().is_some_and(|h| dist(*h, c) > HOLD_CM) {
            self.hold.clear();
        }
        if self.hold.is_empty() {
            self.hold_times.0 = t;
        }
        self.hold_times.1 = t;
        self.hold.push(c);
        if t - self.hold_times.0 >= HOLD_SECONDS {
            self.record(window);
        }
    }

    /// Records the disc centre averaged over the frames of the hold, for the current crosshair.
    fn record(&mut self, window: (u32, u32)) {
        self.check_window(window);
        let Some(i) = self.target() else { return };
        if self.hold.is_empty() {
            self.note = Some("There is no disc to record. Hold the disc still over the cross.".into());
            return;
        }
        let n = self.hold.len() as f64;
        let c: Vec3 = std::array::from_fn(|k| self.hold.iter().map(|p| p[k]).sum::<f64>() / n);
        let tp = TiePoint { projector: projector::crosshair(i, GRID, window), camera: c };
        log::info(&format!("projector set-up: point {} {:?} from {n} frames", i + 1, tp));
        self.points[i] = Some(tp);
        self.history.push(i);
        (self.last, self.note) = (Some(c), None);
        self.hold.clear();
        if self.target().is_none() {
            let points: Vec<TiePoint> = self.points.iter().flatten().copied().collect();
            match projector::solve(&points, window) {
                Ok(cal) => self.result = Some(cal),
                Err(e) => self.note = Some(e),
            }
        }
    }
}

/// The set-up without its window.
pub struct Setup {
    pub settings_dir: PathBuf,
    size: (usize, usize),
    intrinsics: Intrinsics,
    correction: Option<Vec<PixelCorrection>>,
    serial: String,
    pub screens: Vec<Screen>,
    /// The projector's screen, by name.
    pub chosen: Option<String>,
    pub step: Step,
    /// The window's size in pixels and the screen it is on, as the window last reported them.
    pub window: (u32, u32),
    pub monitor: String,
    /// Why the last action did not work.
    pub note: Option<String>,
    layout: Option<BoxLayout>,
    shots: u64,
}

impl Setup {
    /// A set-up for `source`'s camera, keeping its files in `settings_dir`.
    pub fn new(settings_dir: PathBuf, source: &dyn DepthSource) -> Setup {
        let chosen = std::fs::read_to_string(settings_dir.join(SCREEN_FILE)).ok();
        Setup {
            chosen: chosen.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
            settings_dir,
            size: source.size(),
            intrinsics: source.intrinsics(),
            correction: source.pixel_correction(),
            serial: source.describe(),
            screens: Vec::new(),
            step: Step::Screen,
            window: (0, 0),
            monitor: String::new(),
            note: None,
            layout: None,
            shots: 0,
        }
    }

    /// Makes screen `i` the projector's and keeps the choice in `projector-screen.txt`.
    pub fn choose_screen(&mut self, i: usize) {
        let Some(name) = self.screens.get(i).map(|s| s.name.clone()) else { return };
        let path = self.settings_dir.join(SCREEN_FILE);
        let saved = std::fs::create_dir_all(&self.settings_dir)
            .and_then(|()| dump::write_atomic(&path, format!("{name}\n").as_bytes(), &[]));
        self.note = match saved {
            Ok(()) => {
                log::info(&format!("set-up: the projector is screen {name}"));
                None
            }
            Err(e) => Some(format!("The choice could not be saved: {e}")),
        };
        self.chosen = Some(name);
    }

    pub fn open_screens(&mut self) {
        (self.step, self.note) = (Step::Screen, None);
    }

    pub fn open_box(&mut self) {
        (self.step, self.note) = (Step::Box(BoxStep::Flatten), None);
    }

    /// "The sand is flat": the next `BOX_FRAMES` frames make the picture.
    pub fn take_picture(&mut self) {
        (self.step, self.note) = (Step::Box(BoxStep::Capturing(Vec::with_capacity(BOX_FRAMES))), None);
    }

    /// The box for the projector step: the one saved in this run, else the saved file.
    pub fn layout(&self) -> Result<BoxLayout, String> {
        if let Some(l) = &self.layout {
            return Ok(l.clone());
        }
        BoxLayout::read(&self.settings_dir.join(LAYOUT_FILE)).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => "Set up the box first: there is no saved box yet.".to_string(),
            _ => format!("The saved box cannot be used: {e}"),
        })
    }

    pub fn open_projector(&mut self) {
        let (w, h) = self.size;
        let finder = self.layout().and_then(|l| {
            let correction = self.correction.clone().unwrap_or_default();
            Ok((DiskFinder::new(w, h, &self.intrinsics, correction, &l)?, l.base_plane))
        });
        match finder {
            Ok((finder, plane)) => {
                self.note = None;
                self.step = Step::Projector(Box::new(ProjectorStep {
                    finder,
                    background: Background::new(w, h),
                    background_frames: 0,
                    plane,
                    discs: Vec::new(),
                    points: vec![None; 2 * ROUND],
                    history: Vec::new(),
                    hold: Vec::new(),
                    hold_times: (0.0, f64::NEG_INFINITY),
                    last: None,
                    too_low: false,
                    window: self.window,
                    result: None,
                    note: None,
                    saved: false,
                }));
                log::info("set-up: projector step; recording the empty box");
            }
            Err(e) => self.note = Some(e),
        }
    }

    /// One depth frame from the camera. Frames of another size are skipped, as CaptureDepth skips them.
    pub fn frame(&mut self, frame: RawFrame) {
        if (frame.width, frame.height) != self.size || frame.data.len() != self.size.0 * self.size.1 {
            return;
        }
        match &mut self.step {
            Step::Box(BoxStep::Capturing(frames)) => {
                frames.push(frame);
                if frames.len() >= BOX_FRAMES {
                    let frames = std::mem::take(frames);
                    self.picture_taken(&frames);
                }
            }
            Step::Projector(p) => p.frame(frame, self.window),
            _ => {}
        }
    }

    fn picture_taken(&mut self, frames: &[RawFrame]) {
        let cap = boxfit::average_frames(frames, self.size, self.correction.as_deref(), &self.intrinsics, &self.serial);
        if let Err(said) = cap.usable() {
            log::warn(&format!("set-up: {}", said.join(" ")));
            self.step = Step::Box(BoxStep::Refused(said));
            return;
        }
        let (dots, fit, heights) = boxfit::analyse(&cap);
        self.shots += 1;
        let image = shade(&cap, heights.as_deref());
        let (sea, turn, shot) = (SEA_DEFAULT_CM, false, self.shots);
        let mut p = BoxPicture { cap, image, dots, fit, lines: Vec::new(), ok: false, sea, turn, selected: 0, shot };
        p.check();
        log::info(&format!("set-up: box picture of {} frames; first dots {dots:?}; fit {:?}", p.cap.frames, p.fit));
        self.step = Step::Box(BoxStep::Picture(Box::new(p)));
    }

    /// Saves the box as `BoxLayout.txt` (the old one kept under a dated name).
    pub fn save_box(&mut self) {
        let Step::Box(BoxStep::Picture(p)) = &self.step else { return };
        let Some(fit) = &p.fit else { return }; // the status lines say why
        let path = self.settings_dir.join(LAYOUT_FILE);
        let saved = boxfit::to_layout(&p.cap.projection, &fit.plane, &p.dots, p.sea, p.turn)
            .and_then(|l| boxfit::write_layout(&path, &l).map(|()| l).map_err(|e| e.to_string()));
        match saved {
            Ok(l) => {
                log::info(&format!("set-up: dots {:?}, sea {} cm, turned {}", p.dots, p.sea, p.turn));
                (self.layout, self.note) = (Some(l), None);
                self.step = Step::Box(BoxStep::Saved(path));
            }
            Err(e) => {
                log::warn(&format!("set-up: the box was not saved: {e}"));
                self.note = Some(format!("The box could not be saved. {e}"));
            }
        }
    }

    /// The point to record next and its crosshair, in window pixels with y up from the bottom.
    pub fn target(&self) -> Option<(usize, [f64; 2])> {
        let Step::Projector(p) = &self.step else { return None };
        let i = p.target().filter(|_| p.background_frames >= NUM_BACKGROUND_FRAMES && p.result.is_none())?;
        Some((i, projector::crosshair(i, GRID, self.window)))
    }

    /// Space: records the point now, from the frames the disc has been held so far.
    pub fn record(&mut self) {
        if let Step::Projector(p) = &mut self.step {
            if p.background_frames >= NUM_BACKGROUND_FRAMES {
                p.record(self.window);
            }
        }
    }

    /// Backspace: takes back the point recorded last.
    pub fn redo_last(&mut self) {
        if let Step::Projector(p) = &mut self.step {
            if let Some(&i) = p.history.last() {
                p.forget(i..i + 1);
            }
        }
    }

    pub fn redo_point(&mut self, i: usize) {
        if let Step::Projector(p) = &mut self.step {
            p.forget(i..i + 1);
        }
    }

    pub fn redo_all(&mut self) {
        if let Step::Projector(p) = &mut self.step {
            p.forget(0..p.points.len());
        }
    }

    /// Saves the projector matrix, and the window size and screen it was made for in `projector-window.txt`.
    pub fn save_projector(&mut self) {
        let Step::Projector(p) = &mut self.step else { return };
        let Some(cal) = &p.result else { return };
        let monitor = if self.monitor.is_empty() { self.chosen.clone().unwrap_or_default() } else { self.monitor.clone() };
        let text = format!("window {} {}\nscreen {monitor}\n", self.window.0, self.window.1);
        let saved = projector::write_matrix(&self.settings_dir.join(MATRIX_FILE), &cal.matrix)
            .and_then(|()| dump::write_atomic(&self.settings_dir.join(WINDOW_FILE), text.as_bytes(), &[]));
        match saved {
            Ok(()) => {
                log::info(&format!("set-up: saved the projector calibration, RMS {:.2} px, {text}", cal.rms));
                (p.saved, p.note) = (true, None);
            }
            Err(e) => p.note = Some(format!("The calibration could not be saved: {e}")),
        }
    }
}

/// The plain verdict on an error in projector pixels.
pub fn verdict(px: f64) -> &'static str {
    if px <= GOOD_PX {
        "good"
    } else if px <= USABLE_PX {
        "usable"
    } else {
        "redo"
    }
}

/// The box tool's colours for heights above the sand (cm).
const RAMP: [(f32, [f32; 3]); 8] = [
    (-20.0, [40.0, 60.0, 125.0]),
    (-4.0, [85.0, 135.0, 205.0]),
    (-1.0, [205.0, 200.0, 170.0]),
    (0.0, [232.0, 208.0, 150.0]),
    (3.0, [212.0, 178.0, 115.0]),
    (7.0, [190.0, 110.0, 65.0]),
    (12.0, [150.0, 65.0, 55.0]),
    (17.0, [245.0, 245.0, 245.0]),
];

fn ramp(v: f32) -> [f32; 3] {
    for w in RAMP.windows(2) {
        let ((a, ca), (b, cb)) = (w[0], w[1]);
        if v <= b {
            let t = ((v - a) / (b - a)).clamp(0.0, 1.0);
            return std::array::from_fn(|k| ca[k] + t * (cb[k] - ca[k]));
        }
    }
    RAMP[RAMP.len() - 1].1
}

/// The box tool's `shade_picture`: the picture as a person looking down from the camera sees it, coloured by
/// height and lit from the top left so walls stand out; grey where there is no height.
fn shade(cap: &Capture, h: Option<&[f32]>) -> egui::ColorImage {
    let (w, ht) = (cap.width, cap.height);
    let lut: Vec<[f32; 3]> = (0..161).map(|i| ramp(-20.0 + i as f32 / 4.0)).collect();
    let mut rgb = vec![110u8; w * ht * 3];
    let Some(h) = h else { return egui::ColorImage::from_rgb([w, ht], &rgb) };
    for (r, y) in (0..ht).rev().enumerate() {
        for x in 0..w {
            let i = y * w + x;
            let v = h[i];
            if v.is_nan() {
                continue;
            }
            let (left, right) = (if x > 0 { h[i - 1] } else { v }, if x + 1 < w { h[i + 1] } else { v });
            let (up, down) = (if y + 1 < ht { h[i + w] } else { v }, if y > 0 { h[i - w] } else { v });
            let across = if left.is_nan() || right.is_nan() { 0.0 } else { right - left };
            let along = if up.is_nan() || down.is_nan() { 0.0 } else { down - up };
            let s = (1.0 + 0.12 * (across + along)).clamp(0.55, 1.35);
            let c = lut[(((v + 20.0) * 4.0) as i32).clamp(0, 160) as usize];
            for k in 0..3 {
                rgb[3 * (r * w + x) + k] = (c[k] * s).min(255.0) as u8;
            }
        }
    }
    egui::ColorImage::from_rgb([w, ht], &rgb)
}

/// Window pixels as `projector.rs` counts them (y up from the bottom) to egui points (y down from the top).
pub fn to_points(p: [f64; 2], window: (u32, u32), pixels_per_point: f32) -> Pos2 {
    Pos2::new(p[0] as f32, (f64::from(window.1) - p[1]) as f32) / pixels_per_point
}

/// What the window side keeps between frames.
#[derive(Default)]
pub struct View {
    texture: Option<(u64, egui::TextureHandle)>,
    /// "Show here": the screen's index and when its number went up.
    pub show_here: Option<(usize, Instant)>,
    pub quit: bool,
}

impl View {
    /// The screen the window should fill now, by name; None for an ordinary window. `fixed`: the window keeps the
    /// size it was given (`--window`), also for the projector step.
    pub fn fullscreen(&self, s: &Setup, fixed: bool) -> Option<String> {
        if let Some((i, _)) = self.show_here {
            return s.screens.get(i).map(|m| m.name.clone());
        }
        match s.step {
            Step::Projector(_) if !fixed => Some(s.chosen.clone().unwrap_or_default()),
            _ => None,
        }
    }
}

/// A text font of the system: egui is built here without fonts of its own (its "default_fonts" feature is off).
// shortcut: a fixed list of common font files; ship a font with the package (part 7) to be sure of one.
fn system_font() -> Option<Vec<u8>> {
    let fonts = std::env::var_os("WINDIR").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from).join("Fonts");
    let unix = [
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/TTF/DejaVuSans.ttf",
        "/usr/share/fonts/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
        "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
    ];
    let windows = ["segoeui.ttf", "arial.ttf"].map(|f| fonts.join(f));
    unix.iter().map(PathBuf::from).chain(windows).find_map(|p| std::fs::read(p).ok())
}

/// Large text for a person reading at arm's length or at the projector.
pub fn style(ctx: &egui::Context) {
    match system_font() {
        Some(font) => {
            let mut defs = egui::FontDefinitions::empty();
            defs.font_data.insert("text".into(), Arc::new(egui::FontData::from_owned(font)));
            for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                defs.families.insert(family, vec!["text".into()]);
            }
            ctx.set_fonts(defs);
        }
        None => log::warn("set-up: no font found on this PC; the screens will show boxes instead of letters."),
    }
    ctx.set_theme(egui::Theme::Light);
    ctx.all_styles_mut(|st| {
        for (kind, font) in st.text_styles.iter_mut() {
            font.size = match kind {
                TextStyle::Heading => 30.0,
                TextStyle::Small => 17.0,
                _ => 22.0,
            };
        }
        st.spacing.button_padding = Vec2::new(14.0, 8.0);
        st.spacing.item_spacing = Vec2::new(12.0, 12.0);
        (st.spacing.icon_width, st.spacing.icon_width_inner, st.spacing.slider_width) = (26.0, 14.0, 300.0);
    });
}

fn big_button(text: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).size(BIG))
}

fn say(ui: &mut Ui, line: &Line) {
    // A warning says so in words as well as in red.
    ui.label(if line.warning { RichText::new(format!("Warning: {}", line.text)).color(RED) } else { RichText::new(&line.text) });
}

/// The whole set-up page for this frame.
pub fn draw(ui: &mut Ui, s: &mut Setup, v: &mut View) {
    if let Some((i, since)) = v.show_here {
        if since.elapsed() < SHOW_HERE && !ui.input(|inp| inp.key_pressed(Key::Escape)) {
            let size = ui.ctx().viewport_rect().size().min_elem() * 0.6;
            egui::CentralPanel::default().show(ui, |ui| {
                ui.centered_and_justified(|ui| ui.label(RichText::new((i + 1).to_string()).size(size).strong()));
            });
            return;
        }
        v.show_here = None;
    }
    if matches!(s.step, Step::Projector(_)) {
        return projector_page(ui, s, v);
    }
    egui::Panel::top("steps").show(ui, |ui| {
        ui.horizontal(|ui| {
            let at = match s.step {
                Step::Screen => 0,
                Step::Box(_) => 1,
                Step::Projector(_) => 2,
            };
            if ui.selectable_label(at == 0, "1. The projector's screen").clicked() {
                s.open_screens();
            }
            if ui.selectable_label(at == 1, "2. The box").clicked() && at != 1 {
                s.open_box();
            }
            if ui.selectable_label(at == 2, "3. The projector").clicked() {
                s.open_projector();
            }
        });
    });
    match s.step {
        Step::Screen => screen_page(ui, s, v),
        _ => box_page(ui, s, v),
    }
}

fn note(ui: &mut Ui, note: &Option<String>) {
    if let Some(n) = note {
        ui.label(RichText::new(n).color(RED));
    }
}

fn screen_page(ui: &mut Ui, s: &mut Setup, v: &mut View) {
    egui::CentralPanel::default().show(ui, |ui| {
        ui.heading("Which screen is the projector?");
        ui.label("Click \"Show here\" to put a big number on a screen for 3 seconds. Then choose the screen whose number shows on the sand.");
        if s.screens.is_empty() {
            ui.label("No screens were found.");
        }
        for i in 0..s.screens.len() {
            let m = &s.screens[i];
            let text = format!("{}. {}: {} x {} pixels, at {}, {}.", i + 1, m.name, m.size.0, m.size.1, m.position.0, m.position.1);
            let chosen = s.chosen.as_deref() == Some(m.name.as_str());
            ui.horizontal(|ui| {
                if ui.radio(chosen, text).clicked() {
                    s.choose_screen(i);
                }
                if ui.button("Show here").clicked() {
                    v.show_here = Some((i, Instant::now()));
                }
            });
        }
        ui.label(match &s.chosen {
            Some(n) if s.screens.iter().any(|m| &m.name == n) => format!("The projector is {n}."),
            Some(n) => format!("The projector was {n}, which is not connected now. Choose a screen."),
            None => "No screen is chosen yet.".into(),
        });
        note(ui, &s.note);
        if ui.add(big_button("Next: the box")).clicked() {
            s.open_box();
        }
    });
}

fn centred(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    egui::CentralPanel::default().show(ui, |ui| {
        ui.add_space(ui.available_height() * 0.2);
        ui.vertical_centered(add);
    });
}

fn box_page(ui: &mut Ui, s: &mut Setup, v: &mut View) {
    let mut go: Option<fn(&mut Setup)> = None;
    let here = s.note.clone();
    let projector_saved = s.settings_dir.join(MATRIX_FILE).exists();
    let default_dir = default_settings_dir().is_some_and(|d| d == s.settings_dir);
    match &mut s.step {
        Step::Box(BoxStep::Flatten) => centred(ui, |ui| {
            ui.heading("Flatten the sand. Take your hands and tools out of the box.\nThen click:");
            if ui.add(big_button("The sand is flat")).clicked() {
                go = Some(Setup::take_picture);
            }
            note(ui, &here);
        }),
        Step::Box(BoxStep::Capturing(frames)) => centred(ui, |ui| {
            ui.heading("Taking a picture of the sand. This takes a few seconds.");
            ui.spinner();
            ui.label(format!("{} of {BOX_FRAMES} frames.", frames.len()));
        }),
        Step::Box(BoxStep::Refused([title, text])) => centred(ui, |ui| {
            ui.heading(*title);
            ui.label(*text);
            if ui.button("Back").clicked() {
                go = Some(Setup::open_box);
            }
        }),
        Step::Box(BoxStep::Picture(p)) => {
            let ctx = ui.ctx().clone();
            let tex = match &v.texture {
                Some((shot, t)) if *shot == p.shot => t.clone(),
                _ => {
                    let t = ctx.load_texture("box picture", p.image.clone(), egui::TextureOptions::LINEAR);
                    v.texture = Some((p.shot, t.clone()));
                    t
                }
            };
            picture_page(ui, p, &tex, projector_saved, &here, &mut go);
        }
        Step::Box(BoxStep::Saved(path)) => centred(ui, |ui| {
            ui.heading(if default_dir {
                "Saved. The sandbox will use this box from now on.".to_string()
            } else {
                format!("Saved in {}.", path.display())
            });
            ui.label("Next, the projector. Keep your hands and the disc out of the box when you click.");
            if ui.add(big_button("Next: the projector")).clicked() {
                go = Some(Setup::open_projector);
            }
            note(ui, &here);
        }),
        _ => {}
    }
    if let Some(f) = go {
        f(s);
    }
}

fn picture_page(
    ui: &mut Ui,
    p: &mut BoxPicture,
    tex: &egui::TextureHandle,
    projector_saved: bool,
    here: &Option<String>,
    go: &mut Option<fn(&mut Setup)>,
) {
    egui::Panel::top("box title").show(ui, |ui| {
        ui.heading("Drag each dot onto a corner of the sand, where the sand meets the wall of the box.");
    });
    // Room for four lines, so the picture does not change size under a dragged dot.
    let room = 4.0 * ui.text_style_height(&TextStyle::Body) + 4.0 * ui.spacing().item_spacing.y;
    egui::Panel::bottom("box status").min_size(room).show(ui, |ui| {
        for line in &p.lines {
            say(ui, line);
        }
        note(ui, here);
    });
    egui::Panel::right("box side").exact_size(360.0).show(ui, |ui| {
        ui.checkbox(&mut p.turn, "Turn the picture around");
        ui.small(if projector_saved {
            "Use this if the world's name comes out upside down on the sand."
        } else {
            "Use this if the colours come out upside down on the sand."
        });
        ui.separator();
        ui.label(boxfit::sea_text(p.sea));
        // Left is "Less sea": more cm below the sand.
        let mut below = -p.sea;
        ui.add(egui::Slider::new(&mut below, -SEA_MAX_CM..=-SEA_MIN_CM).show_value(false));
        p.sea = -below;
        ui.horizontal(|ui| {
            if ui.button("Less sea").clicked() {
                p.sea = (p.sea + 1).min(SEA_MAX_CM);
            }
            if ui.button("More sea").clicked() {
                p.sea = (p.sea - 1).max(SEA_MIN_CM);
            }
        });
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            if ui.add_enabled(p.ok, big_button("Save")).clicked() {
                *go = Some(Setup::save_box);
            }
            if ui.button("Take the picture again").clicked() {
                *go = Some(Setup::open_box);
            }
        });
    });
    egui::CentralPanel::default().show(ui, |ui| picture_area(ui, p, tex));
}

/// The dots in order around their middle, so the outline does not cross itself.
fn around(dots: &[Dot; 4]) -> Vec<Dot> {
    let c = [0, 1].map(|k| dots.iter().map(|d| d[k]).sum::<f64>() / 4.0);
    let mut v = dots.to_vec();
    v.sort_by(|a, b| (a[1] - c[1]).atan2(a[0] - c[0]).total_cmp(&(b[1] - c[1]).atan2(b[0] - c[0])));
    v
}

fn picture_area(ui: &mut Ui, p: &mut BoxPicture, tex: &egui::TextureHandle) {
    let area = ui.available_rect_before_wrap();
    let back = ui.allocate_rect(area, Sense::click());
    if back.clicked() {
        back.request_focus();
    }
    let (w, h) = (p.cap.width as f32, p.cap.height as f32);
    let s = (area.width() / w).min(area.height() / h);
    let rect = Rect::from_center_size(area.center(), Vec2::new(w * s, h * s));
    let screen = |u: Dot| Pos2::new(rect.min.x + s * u[0] as f32, rect.max.y - s * u[1] as f32);
    let image = |q: Pos2| [f64::from((q.x - rect.min.x) / s), f64::from((rect.max.y - q.y) / s)];
    for i in 0..4 {
        let hit = Rect::from_center_size(screen(p.dots[i]), Vec2::splat(2.0 * HIT_R));
        let r = ui.interact(hit, back.id.with(i), Sense::drag());
        if r.drag_started() {
            back.request_focus();
        }
        if r.dragged() && r.drag_delta() != Vec2::ZERO {
            p.move_dot(i, image(screen(p.dots[i]) + r.drag_delta()));
        }
        if r.hovered() || r.dragged() {
            ui.ctx().set_cursor_icon(if r.dragged() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
        }
    }
    if back.has_focus() {
        let keep = egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() };
        ui.memory_mut(|m| m.set_focus_lock_filter(back.id, keep));
        let (next, step, arrows) = ui.input(|i| {
            let arrows = [Key::ArrowLeft, Key::ArrowRight, Key::ArrowUp, Key::ArrowDown].map(|k| i.key_pressed(k));
            (i.key_pressed(Key::Space) || i.key_pressed(Key::Enter), if i.modifiers.shift { 10.0 } else { 1.0 }, arrows)
        });
        if next {
            p.selected = (p.selected + 1) % 4;
        }
        let moves = [[-step, 0.0], [step, 0.0], [0.0, step], [0.0, -step]];
        for (_, m) in arrows.iter().zip(moves).filter(|(pressed, _)| **pressed) {
            let d = p.dots[p.selected];
            p.move_dot(p.selected, [d[0] + m[0], d[1] + m[1]]);
        }
    }
    let painter = ui.painter_at(area);
    painter.rect_filled(area, 0.0, Color32::from_gray(51));
    painter.image(tex.id(), rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
    let outline: Vec<Pos2> = around(&p.dots).into_iter().map(screen).collect();
    painter.add(Shape::closed_line(outline.clone(), Stroke::new(5.0, Color32::BLACK)));
    painter.add(Shape::closed_line(outline, Stroke::new(2.0, Color32::WHITE)));
    for (i, u) in p.dots.iter().enumerate() {
        let c = screen(*u);
        painter.circle_stroke(c, DOT_R, Stroke::new(8.0, Color32::BLACK));
        painter.circle_stroke(c, DOT_R, Stroke::new(4.0, RING));
        painter.circle_filled(c, 2.5, Color32::BLACK);
        if i == p.selected && back.has_focus() {
            painter.circle_stroke(c, DOT_R + 9.0, Stroke::new(3.0, Color32::WHITE));
        }
    }
}

fn projector_page(ui: &mut Ui, s: &mut Setup, v: &mut View) {
    let (window, ppp) = (s.window, ui.ctx().pixels_per_point());
    let full = ui.ctx().viewport_rect();
    let [space, backspace, escape] = ui.input(|i| [Key::Space, Key::Backspace, Key::Escape].map(|k| i.key_pressed(k)));
    let target = s.target();
    let mut go: Option<fn(&mut Setup)> = None;
    let mut redo = None;
    let Step::Projector(p) = &mut s.step else { return };
    let frame = egui::Frame::NONE.fill(Color32::BLACK).inner_margin(24.0);
    egui::CentralPanel::default().frame(frame).show(ui, |ui| {
        let mut painter = ui.painter().clone();
        painter.set_clip_rect(full);
        ui.style_mut().visuals = egui::Visuals::dark();
        ui.visuals_mut().override_text_color = Some(Color32::WHITE);
        let big = |t: String| RichText::new(t).size(BIG + 6.0);
        let keys = "Space: record the point now. Backspace: redo the last point. Esc: back to the box.";
        if p.background_frames < NUM_BACKGROUND_FRAMES {
            ui.label(big("Recording the empty box. Keep your hands and the disc out of it.".into()));
            ui.label(format!("{} of {NUM_BACKGROUND_FRAMES} frames.", p.background_frames));
            ui.label("Esc: back to the box.");
            return;
        }
        if let Some((i, cross)) = target {
            let c = to_points(cross, window, ppp);
            let line = Stroke::new(3.0 / ppp, Color32::WHITE);
            painter.line_segment([Pos2::new(full.min.x, c.y), Pos2::new(full.max.x, c.y)], line);
            painter.line_segment([Pos2::new(c.x, full.min.y), Pos2::new(c.x, full.max.y)], line);
            if c.y < full.center().y {
                ui.add_space(full.height() * 0.5); // the cross is in the top half: the words go below it
            }
            // On black, so the cross's lines do not run through the words.
            egui::Frame::NONE.fill(Color32::BLACK).show(ui, |ui| {
                if i == ROUND && !p.history.iter().any(|j| *j >= ROUND) {
                    ui.label(big("The first height is done. The set-up needs a second height to be right on all of the sand.".into()));
                }
                let k = i % ROUND + 1;
                ui.label(big(if i < ROUND {
                    format!("First height, point {k} of {ROUND}: hold the disc level with the sand, centred on the cross.")
                } else {
                    format!("Second height, point {k} of {ROUND}: hold the disc about 15-20 cm above the sand, centred on the cross.")
                }));
                let across = 2.0 * DISK_RADIUS;
                ui.label(big(match p.discs.len() {
                    _ if p.too_low => "The disc is at the first height. Hold it about 15-20 cm higher.".into(),
                    0 => format!("No disc is found. Use a flat round disc {across:.0} cm across, and hold it level."),
                    1 if p.last.is_some() => "The point is recorded. Move the disc to the new cross.".into(),
                    1 if p.held() > 0.0 => format!("The disc is found. Hold it still: {:.1} of {HOLD_SECONDS:.0} seconds.", p.held()),
                    1 => "The disc is found. Hold it still.".into(),
                    n => format!("{n} discs are found. Keep only one disc over the sand."),
                }));
                ui.label(keys);
                note(ui, &p.note);
            });
            if space {
                go = Some(Setup::record);
            }
        } else if let Some(cal) = &p.result {
            // Where the calibration puts each disc seen now: a check against the real disc.
            for d in &p.discs {
                let q = to_points(projector::project(&cal.matrix, window, d.center), window, ppp);
                let line = Stroke::new(3.0 / ppp, Color32::WHITE);
                painter.line_segment([q - Vec2::new(40.0, 0.0), q + Vec2::new(40.0, 0.0)], line);
                painter.line_segment([q - Vec2::new(0.0, 40.0), q + Vec2::new(0.0, 40.0)], line);
                painter.text(q + Vec2::new(10.0, 10.0), egui::Align2::LEFT_TOP, "disc", egui::FontId::proportional(BIG), Color32::WHITE);
            }
            ui.label(big(match verdict(cal.rms) {
                "good" => "The calibration is good.".into(),
                "usable" => "The calibration is usable. Redoing the points with the largest error can make it better.".into(),
                _ => "The calibration is not good enough. Redo the points with the largest error.".into(),
            }));
            ui.label(format!("Average error: {:.1} pixels. Good is up to {GOOD_PX:.0}, usable up to {USABLE_PX:.0}.", cal.rms));
            ui.label("Hold the disc over the sand: a cross marked \"disc\" should sit on its centre.");
            note(ui, &p.note);
            if p.saved {
                ui.label(big("Saved. The sandbox will place its picture with this calibration from now on.".into()));
                if ui.add(big_button("Close the set-up")).clicked() {
                    v.quit = true;
                }
            } else {
                ui.horizontal(|ui| {
                    if ui.add(big_button("Save")).clicked() {
                        go = Some(Setup::save_projector);
                    }
                    if ui.button("Start the points again").clicked() {
                        go = Some(Setup::redo_all);
                    }
                });
            }
            egui::ScrollArea::vertical().show(ui, |ui| {
                egui::Grid::new("errors").show(ui, |ui| {
                    for k in 0..ROUND {
                        ui.label(format!("Point {}:", k + 1));
                        for (i, height) in [(k, "first height"), (k + ROUND, "second height")] {
                            let e = cal.errors.get(i).copied().unwrap_or(f64::NAN);
                            ui.label(format!("{height} {e:.1} pixels, {}.", verdict(e)));
                            if ui.button("Redo").clicked() {
                                redo = Some(i);
                            }
                        }
                        ui.end_row();
                    }
                });
            });
        } else {
            note(ui, &p.note);
            if ui.add(big_button("Start the points again")).clicked() {
                go = Some(Setup::redo_all);
            }
        }
    });
    if backspace {
        go = Some(Setup::redo_last);
    }
    if escape {
        go = Some(Setup::open_box);
    }
    if let Some(f) = go {
        f(s);
    }
    if let Some(i) = redo {
        s.redo_point(i);
    }
}

/// How the set-up was started (command line).
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// `synthetic:<scene>` or `file:<prefix>`.
    pub source: Option<String>,
    pub window: Option<(u32, u32)>,
    pub display: Option<String>,
    pub settings_dir: Option<PathBuf>,
}

/// The user's settings folder: `~/.config/arsandbox` on Linux, `%APPDATA%\arsandbox` on Windows.
// shortcut: replace with platform::settings_dir()
pub fn default_settings_dir() -> Option<PathBuf> {
    let (var, sub) = if cfg!(windows) { ("APPDATA", "arsandbox") } else { ("HOME", ".config/arsandbox") };
    std::env::var_os(var).filter(|v| !v.is_empty()).map(|v| PathBuf::from(v).join(sub))
}

pub fn open_source(spec: &str) -> Result<Box<dyn DepthSource>, String> {
    match spec.split_once(':') {
        Some(("synthetic", scene)) => Ok(Box::new(SyntheticSource::new(scene)?)),
        Some(("file", prefix)) => match FileSource::open(prefix) {
            Ok(s) => Ok(Box::new(s)),
            Err(e) => Err(format!("Cannot play the recording: {e}")),
        },
        _ => Err(format!("--source {spec} is not understood: use synthetic:<scene> or file:<prefix>.")),
    }
}

fn screen_name(m: &MonitorHandle, i: usize) -> String {
    m.name().unwrap_or_else(|| format!("Screen {}", i + 1))
}

/// A test's hand on the set-up: called before each frame is drawn; false ends the run.
pub type Driver = Box<dyn FnMut(&mut Setup) -> bool>;

/// Dropped in this order: the window goes last, after the GL surface on it.
struct Win {
    egui: egui_glow::EguiGlow,
    gl: Arc<glow::Context>,
    surface: Surface<WindowSurface>,
    context: PossiblyCurrentContext,
    window: Window,
}

struct App {
    opts: Options,
    setup: Setup,
    view: View,
    frames: mpsc::Receiver<RawFrame>,
    win: Option<Win>,
    /// The screen the window fills now, by name.
    applied: Option<String>,
    driver: Option<Driver>,
    error: Option<String>,
}

impl App {
    fn start(&mut self, el: &ActiveEventLoop) -> Result<Win, String> {
        let screens: Vec<Screen> = el
            .available_monitors()
            .enumerate()
            .map(|(i, m)| Screen { name: screen_name(&m, i), size: m.size().into(), position: m.position().into() })
            .collect();
        log::info(&format!("set-up: screens {screens:?}"));
        if let Some(d) = &self.opts.display {
            if !screens.iter().any(|m| &m.name == d) {
                return Err(format!("There is no screen called {d}."));
            }
        }
        self.setup.screens = screens;
        let attrs = Window::default_attributes().with_title("Sandbox: set up");
        let attrs = match self.opts.window {
            Some((w, h)) => attrs.with_inner_size(winit::dpi::PhysicalSize::new(w, h)).with_resizable(false),
            None => attrs.with_inner_size(winit::dpi::LogicalSize::new(1200.0, 850.0)),
        };
        // As app.rs opens the sandbox's window, without the depth buffer.
        let (window, config) = DisplayBuilder::new()
            .with_window_attributes(Some(attrs))
            .build(el, ConfigTemplateBuilder::new(), |configs| {
                configs.reduce(|a, b| if !b.srgb_capable() && a.srgb_capable() { b } else { a }).expect("a GL config")
            })
            .map_err(|e| format!("This PC's graphics cannot open an OpenGL window: {e}"))?;
        let window = window.ok_or("The window could not be created.")?;
        let raw = window.window_handle().map_err(|e| e.to_string())?.as_raw();
        let ctx_attrs = ContextAttributesBuilder::new()
            .with_profile(GlProfile::Core)
            .with_context_api(ContextApi::OpenGl(Some(Version::new(3, 3))))
            .build(Some(raw));
        let display = config.display();
        let not_current = unsafe { display.create_context(&config, &ctx_attrs) }
            .map_err(|e| format!("This PC's graphics do not offer OpenGL 3.3: {e}"))?;
        let surface_attrs = window.build_surface_attributes(Default::default()).map_err(|e| e.to_string())?;
        let surface = unsafe { display.create_window_surface(&config, &surface_attrs) }.map_err(|e| e.to_string())?;
        let context = not_current.make_current(&surface).map_err(|e| e.to_string())?;
        if let Err(e) = surface.set_swap_interval(&context, SwapInterval::Wait(NonZeroU32::MIN)) {
            log::warn(&format!("Cannot set the swap interval: {e}"));
        }
        let gl = Arc::new(unsafe { glow::Context::from_loader_function_cstr(|s| display.get_proc_address(s)) });
        let egui = egui_glow::EguiGlow::new(el, gl.clone(), None, Some(window.scale_factor() as f32), false);
        style(&egui.egui_ctx);
        Ok(Win { egui, gl, surface, context, window })
    }

    fn redraw(&mut self, el: &ActiveEventLoop) {
        let Some(win) = self.win.as_mut() else { return };
        while let Ok(f) = self.frames.try_recv() {
            self.setup.frame(f);
        }
        let size = win.window.inner_size();
        self.setup.window = (size.width, size.height);
        self.setup.monitor = win.window.current_monitor().and_then(|m| m.name()).unwrap_or_default();
        if let Some(d) = self.driver.as_mut() {
            if !d(&mut self.setup) {
                el.exit();
                return;
            }
        }
        let (setup, view) = (&mut self.setup, &mut self.view);
        win.egui.run(&win.window, |ui| draw(ui, setup, view));
        if self.view.quit {
            el.exit();
        }
        let want = self.view.fullscreen(&self.setup, self.opts.window.is_some());
        if want != self.applied {
            let found = want.as_ref().and_then(|n| el.available_monitors().enumerate().find(|(i, m)| screen_name(m, *i) == *n));
            log::info(&format!("set-up: full screen on {want:?}"));
            win.window.set_fullscreen(want.as_ref().map(|_| Fullscreen::Borderless(found.map(|(_, m)| m))));
            self.applied = want;
        }
        unsafe {
            win.gl.clear_color(0.0, 0.0, 0.0, 1.0);
            win.gl.clear(glow::COLOR_BUFFER_BIT);
        }
        win.egui.paint(&win.window);
        if let Err(e) = win.surface.swap_buffers(&win.context) {
            log::warn(&format!("Cannot show the frame: {e}"));
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.win.is_none() {
            match self.start(el) {
                Ok(w) => self.win = Some(w),
                Err(e) => {
                    self.error = Some(e);
                    el.exit();
                }
            }
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(win) = self.win.as_mut() else { return };
        let _ = win.egui.on_window_event(&win.window, &event);
        match event {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::Resized(size) => {
                if let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) {
                    win.surface.resize(&win.context, w, h);
                }
            }
            WindowEvent::RedrawRequested => self.redraw(el),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _el: &ActiveEventLoop) {
        if let Some(w) = &self.win {
            w.window.request_redraw();
        }
    }

    fn exiting(&mut self, _el: &ActiveEventLoop) {
        if let Some(mut w) = self.win.take() {
            w.egui.destroy();
        }
    }
}

/// Runs the set-up window until it is closed.
pub fn run(opts: Options) -> Result<(), String> {
    run_with(opts, None)
}

/// `run`, with `driver` acting before each frame (tests).
pub fn run_with(opts: Options, driver: Option<Driver>) -> Result<(), String> {
    let dir = opts.settings_dir.clone().or_else(default_settings_dir).ok_or("No settings folder: give --settings-dir <folder>.")?;
    let spec = opts.source.clone().ok_or("No depth source given (--source synthetic:<scene> or file:<prefix>).")?;
    let mut source = open_source(&spec)?;
    let mut setup = Setup::new(dir, source.as_ref());
    if let Some(d) = &opts.display {
        setup.chosen = Some(d.clone());
    }
    log::info(&format!("set-up: depth source {}, settings in {}", source.describe(), setup.settings_dir.display()));
    let (tx, rx) = mpsc::channel();
    source.start(Box::new(move |f| {
        let _ = tx.send(f);
    }));
    let mut builder = EventLoop::builder();
    // A test drives the window from its own thread; the same flag serves X11 and Wayland.
    #[cfg(target_os = "linux")]
    winit::platform::x11::EventLoopBuilderExtX11::with_any_thread(&mut builder, true);
    #[cfg(windows)]
    winit::platform::windows::EventLoopBuilderExtWindows::with_any_thread(&mut builder, true);
    let ran = builder.build().map_err(|e| format!("Cannot open a window on this display: {e}")).and_then(|el| {
        let mut app = App { opts, setup, view: View::default(), frames: rx, win: None, applied: None, driver, error: None };
        el.run_app(&mut app).map_err(|e| e.to_string())?;
        app.error.map_or(Ok(()), Err)
    });
    source.stop();
    ran
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crosshair_pixels_become_points_with_y_down() {
        let c = projector::crosshair(0, GRID, (1024, 768));
        assert_eq!(c, [204.5, 192.5]);
        assert_eq!(to_points(c, (1024, 768), 1.0), Pos2::new(204.5, 575.5));
        assert_eq!(to_points(c, (1024, 768), 2.0), Pos2::new(102.25, 287.75));
    }

    #[test]
    fn verdict_words() {
        assert_eq!([0.5, 3.0, 3.1, 6.0, 6.5].map(verdict), ["good", "good", "usable", "usable", "redo"]);
    }

    #[test]
    fn shading_follows_the_box_tool() {
        assert_eq!(ramp(-30.0), [40.0, 60.0, 125.0]);
        assert_eq!(ramp(0.0), [232.0, 208.0, 150.0]);
        assert_eq!(ramp(1.5), [222.0, 193.0, 132.5]);
        assert_eq!(ramp(30.0), [245.0, 245.0, 245.0]);
        // Row 0 of the capture is the bottom of the picture; a pixel with no height is grey.
        let cap = Capture {
            width: 2,
            height: 2,
            frames: "1".into(),
            serial: "test".into(),
            distortion: false,
            projection: crate::geom::IDENTITY,
            depth: vec![0.0; 4],
        };
        let img = shade(&cap, Some(&[0.0, 0.0, f32::NAN, 0.0]));
        assert_eq!(img.pixels()[0], Color32::from_gray(110));
        assert_eq!(img.pixels()[2], Color32::from_rgb(232, 208, 150));
        assert!(shade(&cap, None).pixels().iter().all(|p| *p == Color32::from_gray(110)));
    }
}
