// AR Sandbox TC: the set-up screens (part 5, set-up): which screen is the projector, the box, the projector.
// Copyright (C) 2026 the AR Sandbox TC authors. The box screens follow bin/arsandbox-calibrate of our C++
// fork, the projector screens CalibrateProjector.cpp of the AR Sandbox by Dr. Oliver Kreylos,
// https://github.com/vrui-vr/arsandbox; both GPL 2 or later.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

// `Setup` is the set-up without a window: fed depth frames and the person's actions, it keeps what each screen
// shows. `draw` puts it on an egui page, and `run` opens the window that feeds both.

use super::boxfit::{self, Capture, Dot, Fit, Line, SEA_DEFAULT_CM, SEA_MAX_CM, SEA_MIN_CM};
use super::disk::{Background, Disk, DiskFinder, Scratch as DiskScratch, DISK_RADIUS, NUM_BACKGROUND_FRAMES};
use super::projector::{self, Calibration, SafeArea, TiePoint, GRID};
use crate::boxlayout::BoxLayout;
use crate::depth::{DepthSource, Intrinsics, PixelCorrection, RawFrame};
use crate::geom::{dist, dot, mag, Plane, Vec3};
use crate::gl::glow;
use crate::settings::Settings;
use crate::{dump, log};
use egui::{Align, Color32, Key, Layout, Pos2, Rect, RichText, Sense, Shape, Stroke, StrokeKind, TextStyle, Ui, UiBuilder, Vec2};
use glow::HasContext;
use glutin::config::{Config, ConfigTemplateBuilder, GlConfig};
use glutin::context::{
    ContextApi, ContextAttributesBuilder, GlProfile, NotCurrentGlContext, PossiblyCurrentContext, PossiblyCurrentGlContext, Version,
};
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
pub const AREA_FILE: &str = "projector-area.txt";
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
const CROSS_ARM_PX: f32 = 48.0;
const CROSS_GAP_PX: f32 = 8.0;
const CROSS_RING_PX: f32 = 12.0;
const DISC_CROSS_PX: f32 = 40.0;
const AREA_BTN_STEP: f64 = 0.005;
const AREA_KEY_STEP: f64 = 0.002;
const AREA_KEY_SHIFT_STEP: f64 = 0.015;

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

/// Sub-steps of the projector calibration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectorPhase {
    FitArea,
    Background,
    Collect,
    Result,
}

/// The projector step: fit the safe area inside the box, record the empty box, collect two rounds, then the result.
pub struct ProjectorStep {
    /// True until the user confirms the safe-area rectangle before background capture.
    pub fitting_area: bool,
    finder: DiskFinder,
    disk_scratch: DiskScratch,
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
    /// The full projector window size the points were recorded at.
    window: (u32, u32),
    pub result: Option<Calibration>,
    pub note: Option<String>,
    pub saved: bool,
}

impl ProjectorStep {
    pub fn phase(&self) -> ProjectorPhase {
        if self.fitting_area {
            ProjectorPhase::FitArea
        } else if self.background_frames < NUM_BACKGROUND_FRAMES {
            ProjectorPhase::Background
        } else if self.target().is_some() {
            ProjectorPhase::Collect
        } else {
            ProjectorPhase::Result
        }
    }

    /// The slot of the next point to record; None once every slot is filled.
    pub fn target(&self) -> Option<usize> {
        self.points.iter().position(Option::is_none)
    }

    fn height(&self, p: Vec3) -> f64 {
        (dot(self.plane.normal, p) - self.plane.offset) / mag(self.plane.normal)
    }

    /// The mean height of the first round's discs above the base plane.
    fn first_height(&self) -> Option<f64> {
        let (sum, count) = self.points[..ROUND]
            .iter()
            .flatten()
            .fold((0.0, 0usize), |(s, n), tp| (s + self.height(tp.camera), n + 1));
        (count > 0).then(|| sum / count as f64)
    }

    /// Current live disc height above the Round 1 mean (in cm), when a single disc is visible during Round 2.
    pub fn live_rise(&self) -> Option<f64> {
        let first = self.first_height()?;
        let [disc] = self.discs[..] else { return None };
        Some((self.height(disc.center) - first).abs())
    }

    /// Number of calibration points recorded across both rounds.
    pub fn completed_count(&self) -> usize {
        self.points.iter().flatten().count()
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
        // A disc held where it is now (checking the result) must move before it counts for the crosshair again.
        let here = match self.discs[..] { [d] => Some(d.center), _ => None };
        (self.result, self.saved, self.last) = (None, false, here);
        self.hold.clear();
    }

    /// Seconds the disc has been held still so far.
    pub fn held(&self) -> f64 {
        if self.hold.is_empty() { 0.0 } else { self.hold_times.1 - self.hold_times.0 }
    }

    fn frame(&mut self, frame: RawFrame, window: (u32, u32), area: SafeArea) {
        if self.fitting_area {
            return;
        }
        let mut data = frame.data;
        if !self.background.process(&mut data) {
            self.background_frames += 1;
            return;
        }
        self.background_frames = NUM_BACKGROUND_FRAMES;
        self.check_window(window);
        self.finder.find_into(&data, &mut self.disk_scratch, &mut self.discs);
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
            self.record(window, area);
        }
    }

    /// Records the disc centre averaged over the frames of the hold, for the current crosshair.
    fn record(&mut self, window: (u32, u32), area: SafeArea) {
        self.check_window(window);
        let Some(i) = self.target() else { return };
        if self.hold.is_empty() {
            self.note = Some("There is no disc to record. Hold the disc still over the cross.".into());
            return;
        }
        let n = self.hold.len() as f64;
        let c: Vec3 = std::array::from_fn(|k| self.hold.iter().map(|p| p[k]).sum::<f64>() / n);
        let tp = TiePoint { projector: projector::crosshair_in(i, GRID, window, area), camera: c };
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
    /// The source's valid raw depth range; other values become `NO_READING` on arrival.
    valid: (u16, u16),
    pub screens: Vec<Screen>,
    /// The projector's screen, by name.
    pub chosen: Option<String>,
    /// Normalized safe bounds inside the projector window (`projector-area.txt`).
    pub area: SafeArea,
    pub step: Step,
    /// The full projector window's size in pixels and the screen it is on, as the window last reported them.
    pub window: (u32, u32),
    pub monitor: String,
    /// Why the last action did not work.
    pub note: Option<String>,
    layout: Option<BoxLayout>,
    shots: u64,
    /// Where the sandbox reads the box and the projector matrix (`boxLayoutFile`, `projectorMatrixFile`).
    layout_file: PathBuf,
    matrix_file: PathBuf,
    area_file: PathBuf,
    /// `projectorScreen` in sandbox.toml: the sandbox opens on it, whatever the set-up chooses.
    fixed_screen: Option<String>,
}

impl Setup {
    /// A set-up for `source`'s camera, keeping its files where the sandbox with `settings` reads them.
    pub fn new(settings_dir: PathBuf, settings: &Settings, source: &dyn DepthSource) -> Setup {
        let fixed_screen = settings.projector_screen.clone().filter(|s| !s.is_empty());
        let saved = std::fs::read_to_string(settings_dir.join(SCREEN_FILE)).ok();
        let area_file = settings_dir.join(AREA_FILE);
        let area = match projector::read_area(&area_file) {
            Ok(a) => a,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => SafeArea::default(),
            Err(e) => {
                log::warn(&format!("set-up: using default safe area ({e})"));
                SafeArea::default()
            }
        };
        Setup {
            chosen: fixed_screen.clone().or(saved.map(|s| s.trim().to_string())).filter(|s| !s.is_empty()),
            area,
            layout_file: crate::app::in_dir(&settings_dir, &settings.box_layout_file),
            matrix_file: crate::app::in_dir(&settings_dir, &settings.projector_matrix_file),
            area_file,
            fixed_screen,
            settings_dir,
            size: source.size(),
            intrinsics: source.intrinsics(),
            correction: source.pixel_correction(),
            valid: source.valid_depth(),
            screens: Vec::new(),
            step: Step::Screen,
            window: (0, 0),
            monitor: String::new(),
            note: None,
            layout: None,
            shots: 0,
        }
    }

    pub fn set_area(&mut self, area: SafeArea) {
        self.area = area.clamped();
    }

    pub fn save_area(&mut self) {
        if let Err(e) = projector::write_area(&self.area_file, self.area) {
            let msg = format!("The safe area could not be saved: {e}");
            log::warn(&format!("set-up: {msg}"));
            if let Step::Projector(p) = &mut self.step {
                p.note = Some(msg);
            } else {
                self.note = Some(msg);
            }
        }
    }

    pub fn reset_area(&mut self) {
        self.area = SafeArea::default();
        self.save_area();
    }

    pub fn confirm_area(&mut self) {
        self.save_area();
        if let Step::Projector(p) = &mut self.step {
            p.fitting_area = false;
            p.check_window(self.window);
            log::info(&format!(
                "set-up: safe area confirmed {:?} (px {:?} of {}x{}); recording the empty box",
                self.area,
                self.area.to_pixels(self.window),
                self.window.0,
                self.window.1
            ));
        }
    }

    pub fn open_fit_area(&mut self) {
        if let Step::Projector(p) = &mut self.step {
            p.fitting_area = true;
            p.hold.clear();
            p.too_low = false;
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
                self.fixed_screen.as_ref().filter(|f| **f != name).map(|f| {
                    format!("sandbox.toml says projectorScreen = \"{f}\", so the sandbox opens there. Remove that line to use {name}.")
                })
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
        BoxLayout::read(&self.layout_file).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => "Set up the box first: there is no saved box yet.".to_string(),
            _ => format!("The saved box cannot be used: {e}"),
        })
    }

    pub fn open_projector(&mut self) {
        let (w, h) = self.size;
        let finder = self.layout().map(|l| {
            let correction = self.correction.clone().unwrap_or_default();
            (DiskFinder::new(w, h, &self.intrinsics, correction, &l), l.base_plane)
        });
        match finder {
            Ok((finder, plane)) => {
                self.note = None;
                self.step = Step::Projector(Box::new(ProjectorStep {
                    fitting_area: true,
                    finder,
                    disk_scratch: DiskScratch::default(),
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
                log::info("set-up: projector step; fitting safe area");
            }
            Err(e) => self.note = Some(e),
        }
    }

    /// One depth frame from the camera. Frames of another size are skipped, as CaptureDepth skips them.
    pub fn frame(&mut self, mut frame: RawFrame) {
        if !matches!(self.step, Step::Box(BoxStep::Capturing(_)) | Step::Projector(_)) {
            return;
        }
        crate::depth::mark_no_reading(&mut frame.data, self.valid);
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
            Step::Projector(p) => p.frame(frame, self.window, self.area),
            _ => {}
        }
    }

    fn picture_taken(&mut self, frames: &[RawFrame]) {
        let cap = boxfit::average_frames(frames, self.size, self.correction.as_deref(), &self.intrinsics);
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
        let path = self.layout_file.clone();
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

    /// The point to record next and its crosshair, in full-window pixels with y up from the bottom.
    pub fn target(&self) -> Option<(usize, [f64; 2])> {
        let Step::Projector(p) = &self.step else { return None };
        let i = p.target().filter(|_| !p.fitting_area && p.background_frames >= NUM_BACKGROUND_FRAMES && p.result.is_none())?;
        Some((i, projector::crosshair_in(i, GRID, self.window, self.area)))
    }

    /// Space: records the point now, from the frames the disc has been held so far.
    pub fn record(&mut self) {
        if let Step::Projector(p) = &mut self.step {
            if !p.fitting_area && p.background_frames >= NUM_BACKGROUND_FRAMES {
                p.record(self.window, self.area);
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
        let text = format!("window {} {}\nscreen {monitor}\n", p.window.0, p.window.1);
        let saved = projector::write_matrix(&self.matrix_file, &cal.matrix)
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
    /// True when a separate fullscreen window drives the projector while this window shows controls.
    pub dual_projector: bool,
    /// Selected safe-area edge for arrow keys: `0=Left, 1=Top, 2=Right, 3=Bottom`.
    pub selected_edge: usize,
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

// Optical Bench design tokens (deep obsidian chrome + laser cyan / amber / emerald / rose semantics).
const BG_VOID: Color32 = Color32::from_rgb(7, 11, 18);
const BG_CHROME: Color32 = Color32::from_rgb(10, 16, 27);
const BG_CARD: Color32 = Color32::from_rgb(15, 23, 38);
const BG_WELL: Color32 = Color32::from_rgb(9, 14, 24);
const BG_HOVER: Color32 = Color32::from_rgb(22, 34, 54);
const BORDER_SUBTLE: Color32 = Color32::from_rgb(30, 44, 68);
const BORDER_STRONG: Color32 = Color32::from_rgb(48, 70, 102);
const CYAN: Color32 = Color32::from_rgb(34, 211, 238);
const CYAN_DEEP: Color32 = Color32::from_rgb(8, 145, 178);
const CYAN_SOFT: Color32 = Color32::from_rgb(103, 232, 249);
const EMERALD: Color32 = Color32::from_rgb(16, 185, 129);
const EMERALD_SOFT: Color32 = Color32::from_rgb(110, 231, 183);
const AMBER: Color32 = Color32::from_rgb(251, 191, 36);
const ROSE: Color32 = Color32::from_rgb(244, 63, 94);
const TARGET_GREEN: Color32 = Color32::from_rgb(32, 235, 122);
const TARGET_RED: Color32 = Color32::from_rgb(255, 56, 68);
const TEXT_HI: Color32 = Color32::from_rgb(241, 245, 249);
const TEXT_MID: Color32 = Color32::from_rgb(148, 163, 184);
const TEXT_DIM: Color32 = Color32::from_rgb(100, 116, 139);

fn c_alpha(c: Color32, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
}

fn aspect_tag(w: u32, h: u32) -> &'static str {
    if w == 0 || h == 0 {
        return "";
    }
    let r = w as f64 / h as f64;
    if (r - 16.0 / 10.0).abs() < 0.03 {
        "16:10"
    } else if (r - 16.0 / 9.0).abs() < 0.03 {
        "16:9"
    } else if (r - 4.0 / 3.0).abs() < 0.03 {
        "4:3"
    } else if (r - 5.0 / 4.0).abs() < 0.03 {
        "5:4"
    } else {
        ""
    }
}

fn verdict_color(px: f64) -> Color32 {
    if px <= GOOD_PX {
        EMERALD
    } else if px <= USABLE_PX {
        AMBER
    } else {
        ROSE
    }
}

fn card_frame() -> egui::Frame {
    egui::Frame::NONE
        .fill(BG_CARD)
        .stroke(Stroke::new(1.0, BORDER_SUBTLE))
        .corner_radius(egui::CornerRadius::same(14))
        .inner_margin(egui::Margin::same(18))
}

fn well_frame() -> egui::Frame {
    egui::Frame::NONE
        .fill(BG_WELL)
        .stroke(Stroke::new(1.0, BORDER_SUBTLE))
        .corner_radius(egui::CornerRadius::same(10))
        .inner_margin(egui::Margin::symmetric(12, 10))
}

fn primary_button(text: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).size(20.0).strong().color(Color32::from_rgb(4, 15, 22)))
        .fill(CYAN)
        .stroke(Stroke::new(1.0, CYAN_SOFT))
        .corner_radius(egui::CornerRadius::same(10))
        .min_size(Vec2::new(0.0, 44.0))
}

fn primary_button_small(text: &str, size: f32) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).size(size).strong().color(Color32::from_rgb(4, 15, 22)))
        .fill(CYAN)
        .stroke(Stroke::new(1.0, CYAN_SOFT))
        .corner_radius(egui::CornerRadius::same(8))
}

fn ghost_button(text: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).size(16.0).color(TEXT_HI))
        .fill(BG_WELL)
        .stroke(Stroke::new(1.0, BORDER_STRONG))
        .corner_radius(egui::CornerRadius::same(9))
        .min_size(Vec2::new(0.0, 38.0))
}

fn pill(ui: &mut Ui, text: &str, color: Color32) {
    egui::Frame::NONE
        .fill(c_alpha(color, 34))
        .stroke(Stroke::new(1.0, c_alpha(color, 130)))
        .corner_radius(egui::CornerRadius::same(255))
        .inner_margin(egui::Margin::symmetric(10, 3))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(12.5).strong().color(color));
        });
}

fn keycap(ui: &mut Ui, key: &str, desc: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        egui::Frame::NONE
            .fill(BG_HOVER)
            .stroke(Stroke::new(1.0, BORDER_STRONG))
            .corner_radius(egui::CornerRadius::same(5))
            .inner_margin(egui::Margin::symmetric(7, 2))
            .show(ui, |ui| {
                ui.label(RichText::new(key).size(12.0).monospace().strong().color(TEXT_HI));
            });
        ui.label(RichText::new(desc).size(13.0).color(TEXT_DIM));
    });
}

fn keycap_hints(ui: &mut Ui, hints: &[(&str, &str)]) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        ui.spacing_mut().item_spacing.y = 6.0;
        for (k, d) in hints {
            keycap(ui, k, d);
        }
    });
}

fn draw_arc(painter: &egui::Painter, center: Pos2, radius: f32, start_angle: f32, end_angle: f32, stroke: Stroke) {
    let span = end_angle - start_angle;
    if span.abs() < 1e-4 {
        return;
    }
    let steps = ((span.abs() * radius / 3.0).ceil() as usize).clamp(8, 72);
    let pts: Vec<Pos2> = (0..=steps)
        .map(|i| {
            let t = i as f32 / steps as f32;
            let a = start_angle + span * t;
            Pos2::new(center.x + radius * a.cos(), center.y + radius * a.sin())
        })
        .collect();
    painter.add(Shape::line(pts, stroke));
}

fn draw_radial_gauge(ui: &mut Ui, size: f32, frac: f32, color: Color32, center_top: &str, center_sub: &str, pulse: Option<f64>) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let painter = ui.painter();
    let c = rect.center();
    let r = size * 0.42;
    let track_w = (size * 0.068).clamp(4.0, 10.0);

    // Subtle outer glow ring
    painter.circle_filled(c, r + track_w * 0.9, c_alpha(color, 10));
    painter.circle_stroke(c, r, Stroke::new(track_w, BORDER_SUBTLE));
    // Soft tick marks around perimeter (optical dial aesthetic)
    for i in 0..24 {
        let a = i as f32 * std::f32::consts::TAU / 24.0;
        let len = if i % 6 == 0 { track_w * 0.7 } else { track_w * 0.35 };
        let r0 = r - track_w * 0.9;
        painter.line_segment(
            [Pos2::new(c.x + r0 * a.cos(), c.y + r0 * a.sin()), Pos2::new(c.x + (r0 - len) * a.cos(), c.y + (r0 - len) * a.sin())],
            Stroke::new(1.0, BORDER_STRONG),
        );
    }

    let start = -std::f32::consts::FRAC_PI_2;
    let f = frac.clamp(0.0, 1.0);
    if f > 0.001 {
        let end = start + std::f32::consts::TAU * f;
        draw_arc(painter, c, r, start, end, Stroke::new(track_w + 6.0, c_alpha(color, 45)));
        draw_arc(painter, c, r, start, end, Stroke::new(track_w, color));
        let tip = Pos2::new(c.x + r * end.cos(), c.y + r * end.sin());
        painter.circle_filled(tip, track_w * 0.52, Color32::WHITE);
    } else if let Some(t) = pulse {
        let a = start + (t * 2.4) as f32;
        draw_arc(painter, c, r, a, a + 1.1, Stroke::new(track_w, c_alpha(color, 150)));
    }

    painter.text(
        c + Vec2::new(0.0, if center_sub.is_empty() { 0.0 } else { -size * 0.055 }),
        egui::Align2::CENTER_CENTER,
        center_top,
        egui::FontId::proportional((size * 0.19).clamp(16.0, 34.0)),
        TEXT_HI,
    );
    if !center_sub.is_empty() {
        painter.text(
            c + Vec2::new(0.0, size * 0.145),
            egui::Align2::CENTER_CENTER,
            center_sub,
            egui::FontId::proportional((size * 0.088).clamp(10.0, 15.0)),
            TEXT_DIM,
        );
    }
}

fn draw_corner_brackets(painter: &egui::Painter, rect: Rect, len: f32, stroke: Stroke) {
    let l = len.min(rect.width() * 0.25).min(rect.height() * 0.25);
    if l <= 1.0 {
        return;
    }
    for (p, dx, dy) in [
        (rect.left_top(), l, l),
        (rect.right_top(), -l, l),
        (rect.left_bottom(), l, -l),
        (rect.right_bottom(), -l, -l),
    ] {
        painter.line_segment([p, Pos2::new(p.x + dx, p.y)], stroke);
        painter.line_segment([p, Pos2::new(p.x, p.y + dy)], stroke);
    }
}

fn note_banner(ui: &mut Ui, note: &Option<String>, color: Color32) {
    if let Some(n) = note {
        egui::Frame::NONE
            .fill(c_alpha(color, 26))
            .stroke(Stroke::new(1.0, c_alpha(color, 120)))
            .corner_radius(egui::CornerRadius::same(10))
            .inner_margin(egui::Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("●").size(12.0).color(color));
                    ui.label(RichText::new(n).size(15.0).color(TEXT_HI));
                });
            });
    }
}

fn draw_check_icon(painter: &egui::Painter, center: Pos2, size: f32, stroke: Stroke) {
    let p0 = center + Vec2::new(-size * 0.36, size * 0.02);
    let p1 = center + Vec2::new(-size * 0.08, size * 0.30);
    let p2 = center + Vec2::new(size * 0.38, -size * 0.28);
    painter.add(Shape::line(vec![p0, p1, p2], stroke));
}

/// Precision dark optical-instrument theme for all calibration windows.
pub fn style(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    let mut visuals = egui::Visuals::dark();
    let track_bg = Color32::from_rgb(27, 40, 62);
    visuals.panel_fill = BG_VOID;
    visuals.window_fill = BG_CARD;
    visuals.extreme_bg_color = track_bg;
    visuals.faint_bg_color = BG_CHROME;
    visuals.override_text_color = Some(TEXT_HI);
    visuals.selection.bg_fill = CYAN_DEEP;
    visuals.selection.stroke = Stroke::new(1.5, CYAN);
    visuals.hyperlink_color = CYAN;
    visuals.widgets.noninteractive.bg_fill = BG_CARD;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER_SUBTLE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_MID);
    visuals.widgets.inactive.bg_fill = track_bg;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER_STRONG);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.2, TEXT_HI);
    visuals.widgets.inactive.corner_radius = egui::CornerRadius::same(8);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(36, 54, 82);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.2, CYAN);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.5, Color32::WHITE);
    visuals.widgets.hovered.corner_radius = egui::CornerRadius::same(8);
    visuals.widgets.active.bg_fill = c_alpha(CYAN_DEEP, 200);
    visuals.widgets.active.bg_stroke = Stroke::new(1.5, CYAN_SOFT);
    visuals.widgets.active.fg_stroke = Stroke::new(1.6, Color32::WHITE);
    visuals.widgets.active.corner_radius = egui::CornerRadius::same(8);
    visuals.slider_trailing_fill = true;
    ctx.set_visuals(visuals);

    ctx.all_styles_mut(|st| {
        for (kind, font) in st.text_styles.iter_mut() {
            font.size = match kind {
                TextStyle::Heading => 26.0,
                TextStyle::Small => 14.0,
                TextStyle::Monospace => 15.0,
                _ => 17.0,
            };
        }
        st.spacing.button_padding = Vec2::new(14.0, 8.0);
        st.spacing.item_spacing = Vec2::new(12.0, 10.0);
        (st.spacing.icon_width, st.spacing.icon_width_inner, st.spacing.slider_width) = (22.0, 12.0, 220.0);
    });
}

fn say(ui: &mut Ui, line: &Line) {
    let (col, txt_col) = if line.warning { (AMBER, TEXT_HI) } else { (EMERALD, TEXT_MID) };
    ui.horizontal_wrapped(|ui| {
        let (badge, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
        let p = ui.painter();
        p.circle_filled(badge.center(), 9.0, c_alpha(col, 38));
        p.circle_stroke(badge.center(), 9.0, Stroke::new(1.0, c_alpha(col, 160)));
        if line.warning {
            p.text(badge.center(), egui::Align2::CENTER_CENTER, "!", egui::FontId::proportional(13.0), col);
        } else {
            draw_check_icon(p, badge.center(), 11.0, Stroke::new(1.9, col));
        }
        ui.label(RichText::new(&line.text).size(15.0).color(txt_col));
    });
}

fn draw_top_stepper(ui: &mut Ui, s: &mut Setup) {
    let active = match s.step {
        Step::Screen => 0,
        Step::Box(_) => 1,
        Step::Projector(_) => 2,
    };
    let screen_done = s.chosen.as_deref().is_some_and(|n| s.screens.iter().any(|m| m.name == n));
    let box_done = s.layout.is_some() || s.layout_file.exists();
    let proj_done = matches!(&s.step, Step::Projector(p) if p.saved) || s.matrix_file.exists();

    let bar_frame = egui::Frame::NONE
        .fill(BG_CHROME)
        .stroke(Stroke::new(1.0, BORDER_SUBTLE))
        .inner_margin(egui::Margin::symmetric(24, 12));
    egui::Panel::top("steps").frame(bar_frame).show(ui, |ui| {
        ui.horizontal(|ui| {
            // Optical brand mark
            let (mark, _) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::hover());
            let mp = ui.painter();
            mp.circle_stroke(mark.center(), 12.0, Stroke::new(1.5, c_alpha(CYAN, 180)));
            mp.circle_stroke(mark.center(), 6.0, Stroke::new(1.0, c_alpha(CYAN, 90)));
            mp.circle_filled(mark.center(), 2.5, CYAN);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.label(RichText::new("AR SANDBOX TC").size(13.0).strong().color(TEXT_HI));
                ui.label(RichText::new("OPTICAL CALIBRATION").size(10.0).color(CYAN));
            });

            ui.add_space(28.0);

            let steps = [
                (0, "Display", screen_done),
                (1, "Sand Box", box_done),
                (2, "Projector", proj_done),
            ];
            let mut nav: Option<usize> = None;
            for (idx, label, done) in steps {
                let is_active = active == idx;
                let accent = if is_active {
                    CYAN
                } else if done {
                    EMERALD
                } else {
                    TEXT_DIM
                };
                let (resp, _) = {
                    let pill_bg = if is_active { c_alpha(CYAN, 26) } else { Color32::TRANSPARENT };
                    let pill_bd = if is_active { c_alpha(CYAN, 130) } else { Color32::TRANSPARENT };
                    let inner = egui::Frame::NONE
                        .fill(pill_bg)
                        .stroke(Stroke::new(1.0, pill_bd))
                        .corner_radius(egui::CornerRadius::same(255))
                        .inner_margin(egui::Margin::symmetric(10, 5))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 7.0;
                                let (dot_r, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
                                let dp = ui.painter();
                                dp.circle_filled(dot_r.center(), 10.5, if is_active { CYAN } else if done { c_alpha(EMERALD, 45) } else { BG_WELL });
                                dp.circle_stroke(dot_r.center(), 10.5, Stroke::new(1.2, accent));
                                if done && !is_active {
                                    draw_check_icon(dp, dot_r.center(), 12.0, Stroke::new(2.0, accent));
                                } else {
                                    dp.text(
                                        dot_r.center(),
                                        egui::Align2::CENTER_CENTER,
                                        (idx + 1).to_string(),
                                        egui::FontId::proportional(12.0),
                                        if is_active { Color32::from_rgb(5, 16, 24) } else { accent },
                                    );
                                }
                                ui.label(RichText::new(label).size(15.0).strong().color(if is_active { TEXT_HI } else if done { TEXT_MID } else { TEXT_DIM }));
                            });
                        });
                    (inner.response.interact(Sense::click()), ())
                };
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if resp.clicked() && !is_active {
                    nav = Some(idx);
                }
                if idx < 2 {
                    let (line_r, _) = ui.allocate_exact_size(Vec2::new(34.0, 20.0), Sense::hover());
                    let line_col = if done { c_alpha(EMERALD, 150) } else { BORDER_STRONG };
                    ui.painter().line_segment(
                        [Pos2::new(line_r.min.x, line_r.center().y), Pos2::new(line_r.max.x, line_r.center().y)],
                        Stroke::new(1.5, line_col),
                    );
                }
            }
            if let Some(target) = nav {
                match target {
                    0 => s.open_screens(),
                    1 => s.open_box(),
                    _ => s.open_projector(),
                }
            }

            // Right-aligned live hardware telemetry pill
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let sensor = format!("{}×{} depth", s.size.0, s.size.1);
                pill(ui, &sensor, EMERALD);
                if let Some(name) = s.chosen.as_deref() {
                    pill(ui, name, CYAN);
                }
            });
        });
    });
}

/// The whole set-up page for this frame.
pub fn draw(ui: &mut Ui, s: &mut Setup, v: &mut View) {
    if let Some((i, since)) = v.show_here {
        if since.elapsed() < SHOW_HERE && !ui.input(|inp| inp.key_pressed(Key::Escape)) {
            let elapsed = since.elapsed().as_secs_f32();
            let remain = (1.0_f32 - elapsed / SHOW_HERE.as_secs_f32()).clamp(0.0, 1.0);
            let full = ui.ctx().viewport_rect();
            let screen = s.screens.get(i);
            egui::CentralPanel::default().frame(egui::Frame::NONE.fill(Color32::BLACK)).show(ui, |ui| {
                let p = ui.painter();
                let inset = full.shrink(28.0);
                p.rect_stroke(inset, 0.0, Stroke::new(1.5, c_alpha(CYAN, 110)), StrokeKind::Inside);
                draw_corner_brackets(p, inset, 56.0, Stroke::new(4.0, CYAN));
                let radius = full.size().min_elem() * 0.28;
                p.circle_stroke(full.center(), radius, Stroke::new(2.0, c_alpha(CYAN, 80)));
                draw_arc(
                    p,
                    full.center(),
                    radius,
                    -std::f32::consts::FRAC_PI_2,
                    -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * remain,
                    Stroke::new(4.0, CYAN),
                );
                let num_size = full.size().min_elem() * 0.36;
                p.text(full.center() - Vec2::new(0.0, 12.0), egui::Align2::CENTER_CENTER, (i + 1).to_string(), egui::FontId::proportional(num_size), Color32::WHITE);
                if let Some(m) = screen {
                    let meta = format!("{}  ·  {} × {} px", m.name, m.size.0, m.size.1);
                    p.text(
                        Pos2::new(full.center().x, full.center().y + radius + 34.0),
                        egui::Align2::CENTER_CENTER,
                        meta,
                        egui::FontId::proportional(24.0),
                        CYAN_SOFT,
                    );
                }
            });
            return;
        }
        v.show_here = None;
    }
    if matches!(s.step, Step::Projector(_)) {
        if v.dual_projector {
            draw_top_stepper(ui, s);
        }
        return projector_page(ui, s, v);
    }
    draw_top_stepper(ui, s);
    match s.step {
        Step::Screen => screen_page(ui, s, v),
        _ => box_page(ui, s, v),
    }
}

fn draw_monitor_topology(ui: &mut Ui, s: &mut Setup) {
    if s.screens.is_empty() {
        return;
    }
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for m in &s.screens {
        min_x = min_x.min(m.position.0 as f32);
        min_y = min_y.min(m.position.1 as f32);
        max_x = max_x.max((m.position.0 + m.size.0 as i32) as f32);
        max_y = max_y.max((m.position.1 + m.size.1 as i32) as f32);
    }
    let span_w = (max_x - min_x).max(1.0);
    let span_h = (max_y - min_y).max(1.0);
    let box_w = ui.available_width().min(760.0).max(260.0);
    let box_h = 180.0;
    let (canvas, _) = ui.allocate_exact_size(Vec2::new(box_w, box_h), Sense::hover());
    let p = ui.painter();
    p.rect_filled(canvas, 12.0, BG_WELL);
    p.rect_stroke(canvas, 12.0, Stroke::new(1.0, BORDER_SUBTLE), StrokeKind::Inside);

    let pad = 22.0;
    let scale = ((canvas.width() - 2.0 * pad) / span_w).min((canvas.height() - 2.0 * pad) / span_h);
    let used = Vec2::new(span_w * scale, span_h * scale);
    let origin = canvas.center() - used * 0.5;

    let mut pick: Option<usize> = None;
    for (i, m) in s.screens.iter().enumerate() {
        let r = Rect::from_min_size(
            Pos2::new(origin.x + (m.position.0 as f32 - min_x) * scale, origin.y + (m.position.1 as f32 - min_y) * scale),
            Vec2::new(m.size.0 as f32 * scale, m.size.1 as f32 * scale),
        )
        .shrink(4.0);
        let resp = ui.interact(r, canvas_id(ui, i), Sense::click());
        let chosen = s.chosen.as_deref() == Some(m.name.as_str());
        let fill = if chosen {
            c_alpha(CYAN_DEEP, 70)
        } else if resp.hovered() {
            BG_HOVER
        } else {
            BG_CARD
        };
        let bd = if chosen {
            CYAN
        } else if resp.hovered() {
            CYAN_SOFT
        } else {
            BORDER_STRONG
        };
        if chosen {
            p.rect_stroke(r.expand(2.5), 9.0, Stroke::new(3.0, c_alpha(CYAN, 50)), StrokeKind::Outside);
        }
        p.rect_filled(r, 7.0, fill);
        p.rect_stroke(r, 7.0, Stroke::new(if chosen { 2.0 } else { 1.2 }, bd), StrokeKind::Inside);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if resp.clicked() {
            pick = Some(i);
        }
        p.text(r.center() - Vec2::new(0.0, 14.0), egui::Align2::CENTER_CENTER, (i + 1).to_string(), egui::FontId::proportional(20.0), if chosen { CYAN_SOFT } else { TEXT_HI });
        p.text(r.center() + Vec2::new(0.0, 6.0), egui::Align2::CENTER_CENTER, &m.name, egui::FontId::proportional(13.0), if chosen { TEXT_HI } else { TEXT_MID });
        p.text(
            r.center() + Vec2::new(0.0, 22.0),
            egui::Align2::CENTER_CENTER,
            format!("{}×{}", m.size.0, m.size.1),
            egui::FontId::monospace(11.0),
            if chosen { CYAN } else { TEXT_DIM },
        );
    }
    if let Some(i) = pick {
        s.choose_screen(i);
    }
}

fn canvas_id(ui: &Ui, i: usize) -> egui::Id {
    ui.scope_id().with("monitor_topo").with(i)
}

fn screen_page(ui: &mut Ui, s: &mut Setup, v: &mut View) {
    egui::CentralPanel::default().frame(egui::Frame::NONE.fill(BG_VOID).inner_margin(egui::Margin::symmetric(32, 24))).show(ui, |ui| {
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.set_max_width(760.0);
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    ui.label(RichText::new("STEP 1 OF 3").size(12.0).strong().color(CYAN));
                    ui.add_space(2.0);
                    ui.label(RichText::new("Select the projector display").size(30.0).strong().color(TEXT_HI));
                    ui.label(RichText::new("Choose the HDMI output feeding your sandbox projector. Use \"Show here\" to flash a numbered reticle on that screen for 3 seconds.").size(16.0).color(TEXT_MID));
                    ui.add_space(16.0);

                    if s.screens.is_empty() {
                        card_frame().show(ui, |ui| {
                            ui.label(RichText::new("No connected displays were detected.").size(17.0).color(AMBER));
                        });
                    } else {
                        draw_monitor_topology(ui, s);
                        ui.add_space(16.0);
                        for i in 0..s.screens.len() {
                            let m = s.screens[i].clone();
                            let chosen = s.chosen.as_deref() == Some(m.name.as_str());
                            let card = egui::Frame::NONE
                                .fill(if chosen { c_alpha(CYAN_DEEP, 36) } else { BG_CARD })
                                .stroke(Stroke::new(if chosen { 1.5 } else { 1.0 }, if chosen { CYAN } else { BORDER_SUBTLE }))
                                .corner_radius(egui::CornerRadius::same(12))
                                .inner_margin(egui::Margin::symmetric(16, 12));
                            let resp = card.show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    let (badge, _) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::hover());
                                    let bp = ui.painter();
                                    bp.circle_filled(badge.center(), 15.0, if chosen { CYAN } else { BG_WELL });
                                    bp.circle_stroke(badge.center(), 15.0, Stroke::new(1.2, if chosen { CYAN_SOFT } else { BORDER_STRONG }));
                                    bp.text(
                                        badge.center(),
                                        egui::Align2::CENTER_CENTER,
                                        (i + 1).to_string(),
                                        egui::FontId::proportional(15.0),
                                        if chosen { Color32::from_rgb(5, 16, 24) } else { TEXT_HI },
                                    );
                                    ui.add_space(4.0);
                                    ui.vertical(|ui| {
                                        ui.spacing_mut().item_spacing.y = 2.0;
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new(&m.name).size(18.0).strong().color(TEXT_HI));
                                            if chosen {
                                                pill(ui, "PROJECTOR", CYAN);
                                            }
                                            let tag = aspect_tag(m.size.0, m.size.1);
                                            if !tag.is_empty() {
                                                pill(ui, tag, TEXT_DIM);
                                            }
                                        });
                                        ui.label(RichText::new(format!("{} × {} px  ·  origin ({}, {})", m.size.0, m.size.1, m.position.0, m.position.1)).size(13.5).monospace().color(TEXT_DIM));
                                    });
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui.add(ghost_button("Show here")).clicked() {
                                            v.show_here = Some((i, Instant::now()));
                                        }
                                        if !chosen && ui.button(RichText::new("Select").size(15.0).color(CYAN_SOFT)).clicked() {
                                            s.choose_screen(i);
                                        }
                                    });
                                });
                            });
                            let _ = resp;
                            ui.add_space(8.0);
                        }
                    }

                    if let Some(n) = &s.chosen {
                        if !s.screens.iter().any(|m| &m.name == n) {
                            note_banner(ui, &Some(format!("Previously selected display \"{n}\" is not connected. Choose an active screen above.")), AMBER);
                            ui.add_space(8.0);
                        }
                    }
                    note_banner(ui, &s.note, ROSE);
                    ui.add_space(16.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(primary_button("Next: Sand Box  >")).clicked() {
                            s.open_box();
                        }
                    });
                });
            });
        });
    });
}

fn centred_card(ui: &mut Ui, max_w: f32, add: impl FnOnce(&mut Ui)) {
    egui::CentralPanel::default().frame(egui::Frame::NONE.fill(BG_VOID).inner_margin(egui::Margin::same(24))).show(ui, |ui| {
        ui.vertical_centered(|ui| {
            let h = ui.available_height();
            ui.add_space((h * 0.14).max(16.0));
            ui.set_max_width(max_w);
            card_frame().show(ui, |ui| {
                ui.vertical_centered(add);
            });
        });
    });
}

fn draw_box_schematic(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(220.0, 140.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 10.0, BG_WELL);
    p.rect_stroke(rect, 10.0, Stroke::new(1.0, BORDER_SUBTLE), StrokeKind::Inside);
    let box_r = rect.shrink2(Vec2::new(28.0, 22.0));
    p.rect_stroke(box_r, 3.0, Stroke::new(2.0, BORDER_STRONG), StrokeKind::Inside);
    draw_corner_brackets(p, box_r, 16.0, Stroke::new(2.5, CYAN));
    // Subtle flat-sand contour lines
    for i in 1..4 {
        let y = box_r.min.y + box_r.height() * (i as f32 / 4.0);
        p.line_segment([Pos2::new(box_r.min.x + 8.0, y), Pos2::new(box_r.max.x - 8.0, y)], Stroke::new(1.0, c_alpha(CYAN, 40)));
    }
    for i in 1..5 {
        let x = box_r.min.x + box_r.width() * (i as f32 / 5.0);
        p.line_segment([Pos2::new(x, box_r.min.y + 8.0), Pos2::new(x, box_r.max.y - 8.0)], Stroke::new(1.0, c_alpha(CYAN, 40)));
    }
    for c in [box_r.left_top(), box_r.right_top(), box_r.left_bottom(), box_r.right_bottom()] {
        p.circle_filled(c, 4.0, AMBER);
    }
}

fn draw_sea_diagram(ui: &mut Ui, sea_cm: i32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 54.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 8.0, BG_WELL);
    p.rect_stroke(rect, 8.0, Stroke::new(1.0, BORDER_SUBTLE), StrokeKind::Inside);
    let sand_y = rect.min.y + rect.height() * 0.45;
    let frac = (sea_cm as f32 - SEA_MIN_CM as f32) / (SEA_MAX_CM as f32 - SEA_MIN_CM as f32);
    let water_y = rect.min.y + 10.0 + frac.clamp(0.0, 1.0) * (rect.height() - 20.0);
    // Water fill below water_y
    let w_rect = Rect::from_min_max(Pos2::new(rect.min.x + 2.0, water_y), Pos2::new(rect.max.x - 2.0, rect.max.y - 2.0));
    p.rect_filled(w_rect, 6.0, c_alpha(CYAN_DEEP, 70));
    p.line_segment([Pos2::new(rect.min.x + 4.0, water_y), Pos2::new(rect.max.x - 4.0, water_y)], Stroke::new(1.8, CYAN));
    // Sand surface datum line
    p.line_segment([Pos2::new(rect.min.x + 6.0, sand_y), Pos2::new(rect.max.x - 6.0, sand_y)], Stroke::new(2.0, AMBER));
    p.text(Pos2::new(rect.min.x + 10.0, sand_y - 3.0), egui::Align2::LEFT_BOTTOM, "FLAT SAND", egui::FontId::monospace(9.5), AMBER);
    p.text(Pos2::new(rect.max.x - 10.0, water_y - 3.0), egui::Align2::RIGHT_BOTTOM, "SEA LEVEL", egui::FontId::monospace(9.5), CYAN_SOFT);
}

fn box_page(ui: &mut Ui, s: &mut Setup, v: &mut View) {
    let mut go: Option<fn(&mut Setup)> = None;
    let here = s.note.clone();
    let projector_saved = s.matrix_file.exists();
    let default_dir = crate::platform::settings_dir() == s.settings_dir;
    match &mut s.step {
        Step::Box(BoxStep::Flatten) => centred_card(ui, 560.0, |ui| {
            ui.label(RichText::new("STEP 2 OF 3  ·  BOX BOUNDS").size(12.0).strong().color(CYAN));
            ui.add_space(6.0);
            draw_box_schematic(ui);
            ui.add_space(12.0);
            ui.label(RichText::new("Flatten the sand surface").size(28.0).strong().color(TEXT_HI));
            ui.label(RichText::new("Smooth the sand evenly across the box and keep hands, rakes, and calibration discs out of the camera's view.").size(16.0).color(TEXT_MID));
            ui.add_space(18.0);
            if ui.add(primary_button("The sand is flat — Capture")).clicked() {
                go = Some(Setup::take_picture);
            }
            if here.is_some() {
                ui.add_space(10.0);
                note_banner(ui, &here, ROSE);
            }
        }),
        Step::Box(BoxStep::Capturing(frames)) => centred_card(ui, 460.0, |ui| {
            let n = frames.len();
            let frac = n as f32 / BOX_FRAMES as f32;
            ui.label(RichText::new("SCANNING BOX").size(12.0).strong().color(CYAN));
            ui.add_space(12.0);
            draw_radial_gauge(ui, 168.0, frac, CYAN, &format!("{:.0}%", frac * 100.0), &format!("{n} / {BOX_FRAMES} frames"), Some(ui.input(|i| i.time)));
            ui.add_space(12.0);
            ui.label(RichText::new("Averaging depth frames…").size(22.0).strong().color(TEXT_HI));
            ui.label(RichText::new("Hold still and keep the box completely clear.").size(15.0).color(TEXT_MID));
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
        Step::Box(BoxStep::Saved(path)) => centred_card(ui, 540.0, |ui| {
            let (badge, _) = ui.allocate_exact_size(Vec2::splat(64.0), Sense::hover());
            let bp = ui.painter();
            bp.circle_filled(badge.center(), 28.0, c_alpha(EMERALD, 36));
            bp.circle_stroke(badge.center(), 28.0, Stroke::new(2.0, EMERALD));
            draw_check_icon(bp, badge.center(), 28.0, Stroke::new(3.5, EMERALD));
            ui.add_space(10.0);
            ui.label(RichText::new("Box bounds saved").size(28.0).strong().color(TEXT_HI));
            ui.label(
                RichText::new(if default_dir {
                    "Your sandbox geometry is stored in BoxLayout.txt.".to_string()
                } else {
                    format!("Saved to {}", path.display())
                })
                .size(15.0)
                .color(TEXT_MID),
            );
            ui.add_space(10.0);
            well_frame().show(ui, |ui| {
                ui.label(RichText::new("Next, fit the projector's safe border inside your sand walls and run optical calibration. Keep hands and discs clear.").size(14.5).color(TEXT_MID));
            });
            ui.add_space(16.0);
            if ui.add(primary_button("Next: Projector Calibration  >")).clicked() {
                go = Some(Setup::open_projector);
            }
            if here.is_some() {
                ui.add_space(8.0);
                note_banner(ui, &here, ROSE);
            }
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
    let bottom_bar = egui::Frame::NONE
        .fill(BG_CHROME)
        .stroke(Stroke::new(1.0, BORDER_SUBTLE))
        .inner_margin(egui::Margin::symmetric(20, 8));
    egui::Panel::bottom("box hints").frame(bottom_bar).show(ui, |ui| {
        keycap_hints(ui, &[("Drag", "place corner"), ("Space", "next corner"), ("Arrows", "nudge"), ("Shift+Arrows", "coarse nudge")]);
    });

    let side_frame = egui::Frame::NONE
        .fill(BG_CHROME)
        .stroke(Stroke::new(1.0, BORDER_SUBTLE))
        .inner_margin(egui::Margin::same(16));
    egui::Panel::right("box side").frame(side_frame).exact_size(360.0).show(ui, |ui| {
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.label(RichText::new("BOX CORNERS").size(11.5).strong().color(CYAN));
            ui.label(RichText::new("Align the 4 corner reticles where sand meets the inside walls.").size(15.0).color(TEXT_MID));
            ui.add_space(8.0);

            well_frame().show(ui, |ui| {
                for line in &p.lines {
                    say(ui, line);
                }
                if let Some(n) = here {
                    ui.label(RichText::new(n).size(14.0).color(ROSE));
                }
            });
            ui.add_space(10.0);

            well_frame().show(ui, |ui| {
                ui.checkbox(&mut p.turn, RichText::new("Turn the picture around (180°)").size(15.5).color(TEXT_HI));
                ui.label(
                    RichText::new(if projector_saved {
                        "Toggle if world labels appear upside down on the sand."
                    } else {
                        "Toggle if elevation colors appear upside down on the sand."
                    })
                    .size(12.5)
                    .color(TEXT_DIM),
                );
            });
            ui.add_space(10.0);

            well_frame().show(ui, |ui| {
                ui.label(RichText::new("SEA LEVEL").size(11.0).strong().color(CYAN));
                ui.label(RichText::new(boxfit::sea_text(p.sea)).size(15.0).color(TEXT_HI));
                draw_sea_diagram(ui, p.sea);
                let mut below = -p.sea;
                ui.spacing_mut().slider_width = (ui.available_width() - 28.0).max(120.0);
                ui.add(egui::Slider::new(&mut below, -SEA_MAX_CM..=-SEA_MIN_CM).trailing_fill(true).show_value(false));
                p.sea = -below;
                ui.horizontal(|ui| {
                    if ui.add(ghost_button("−  Less sea")).clicked() {
                        p.sea = (p.sea + 1).min(SEA_MAX_CM);
                    }
                    if ui.add(ghost_button("+  More sea")).clicked() {
                        p.sea = (p.sea - 1).max(SEA_MIN_CM);
                    }
                });
            });

            ui.add_space(14.0);
            if ui.add_enabled(p.ok, primary_button("Save Box Bounds")).clicked() {
                *go = Some(Setup::save_box);
            }
            ui.add_space(6.0);
            if ui.add(ghost_button("Take the picture again")).clicked() {
                *go = Some(Setup::open_box);
            }
        });
    });

    egui::CentralPanel::default().frame(egui::Frame::NONE.fill(BG_VOID).inner_margin(egui::Margin::same(14))).show(ui, |ui| {
        picture_area(ui, p, tex);
    });
}

fn picture_area(ui: &mut Ui, p: &mut BoxPicture, tex: &egui::TextureHandle) {
    let area = ui.available_rect_before_wrap();
    let back = ui.allocate_rect(area, Sense::click());
    if back.clicked() {
        back.request_focus();
    }
    let (w, h) = (p.cap.width as f32, p.cap.height as f32);
    let s = ((area.width() - 16.0) / w).min((area.height() - 16.0) / h).max(0.01);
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
    painter.rect_filled(area, 12.0, BG_WELL);
    painter.rect_stroke(area, 12.0, Stroke::new(1.0, BORDER_SUBTLE), StrokeKind::Inside);
    painter.image(tex.id(), rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
    painter.rect_stroke(rect, 0.0, Stroke::new(1.0, c_alpha(CYAN, 80)), StrokeKind::Outside);

    let outline: Vec<Pos2> = boxfit::ring(p.dots, |d| *d).into_iter().map(screen).collect();
    // Subtle glowing polygon outline
    painter.add(Shape::closed_line(outline.clone(), Stroke::new(6.0, c_alpha(if p.ok { CYAN } else { AMBER }, 55))));
    painter.add(Shape::closed_line(outline.clone(), Stroke::new(2.0, if p.ok { CYAN } else { AMBER })));

    // Subtle internal alignment grid (bilinear interpolation of corners)
    let bilerp = |u: f32, v: f32| {
        let a = outline[0].to_vec2() * (1.0 - u) + outline[1].to_vec2() * u;
        let b = outline[3].to_vec2() * (1.0 - u) + outline[2].to_vec2() * u;
        (a * (1.0 - v) + b * v).to_pos2()
    };
    if outline.len() == 4 {
        let grid_stroke = Stroke::new(1.0, c_alpha(Color32::WHITE, 45));
        for k in 1..4 {
            let t = k as f32 / 4.0;
            painter.line_segment([bilerp(t, 0.0), bilerp(t, 1.0)], grid_stroke);
            painter.line_segment([bilerp(0.0, t), bilerp(1.0, t)], grid_stroke);
        }
    }

    // Precision optical corner reticle handles
    for (i, u) in p.dots.iter().enumerate() {
        let c = screen(*u);
        let active = i == p.selected && back.has_focus();
        let accent = if active { AMBER } else { CYAN };
        painter.circle_filled(c, DOT_R + 4.0, c_alpha(Color32::BLACK, 140));
        painter.circle_stroke(c, DOT_R + 4.0, Stroke::new(3.0, c_alpha(accent, if active { 140 } else { 70 })));
        painter.circle_stroke(c, DOT_R, Stroke::new(2.2, accent));
        let gap = 5.0;
        let arm = DOT_R + 5.0;
        painter.line_segment([Pos2::new(c.x - arm, c.y), Pos2::new(c.x - gap, c.y)], Stroke::new(1.6, Color32::WHITE));
        painter.line_segment([Pos2::new(c.x + gap, c.y), Pos2::new(c.x + arm, c.y)], Stroke::new(1.6, Color32::WHITE));
        painter.line_segment([Pos2::new(c.x, c.y - arm), Pos2::new(c.x, c.y - gap)], Stroke::new(1.6, Color32::WHITE));
        painter.line_segment([Pos2::new(c.x, c.y + gap), Pos2::new(c.x, c.y + arm)], Stroke::new(1.6, Color32::WHITE));
        painter.circle_filled(c, 2.5, Color32::WHITE);
        let tag_pos = c + Vec2::new(DOT_R + 8.0, -(DOT_R + 6.0));
        painter.text(tag_pos + Vec2::splat(1.0), egui::Align2::LEFT_TOP, (i + 1).to_string(), egui::FontId::monospace(12.0), Color32::BLACK);
        painter.text(tag_pos, egui::Align2::LEFT_TOP, (i + 1).to_string(), egui::FontId::monospace(12.0), accent);
    }
}

fn safe_rect_points(area: SafeArea, window: (u32, u32), ppp: f32, viewport: Rect) -> Rect {
    if window.0 == 0 || window.1 == 0 || !(ppp > 0.0) {
        return viewport;
    }
    let (x0, y0, x1, y1) = area.to_pixels(window);
    let r = Rect::from_min_max(Pos2::new(x0 as f32, y0 as f32) / ppp, Pos2::new(x1 as f32, y1 as f32) / ppp);
    let clipped = r.intersect(viewport);
    if clipped.is_positive() { clipped } else { viewport }
}

fn draw_bounded_arm(painter: &egui::Painter, inner: Rect, a: Pos2, b: Pos2, stroke: Stroke) {
    if (a.x - b.x).abs() < 1e-3 {
        let x = a.x;
        if x < inner.min.x || x > inner.max.x {
            return;
        }
        let (y0, y1) = (a.y.min(b.y).max(inner.min.y), a.y.max(b.y).min(inner.max.y));
        if y1 > y0 {
            painter.line_segment([Pos2::new(x, y0), Pos2::new(x, y1)], stroke);
        }
    } else {
        let y = a.y;
        if y < inner.min.y || y > inner.max.y {
            return;
        }
        let (x0, x1) = (a.x.min(b.x).max(inner.min.x), a.x.max(b.x).min(inner.max.x));
        if x1 > x0 {
            painter.line_segment([Pos2::new(x0, y), Pos2::new(x1, y)], stroke);
        }
    }
}

fn target_locked(p: &ProjectorStep) -> bool {
    p.discs.len() == 1 && p.last.is_none() && !p.too_low
}

fn draw_bounded_crosshair_rich(
    painter: &egui::Painter,
    safe_rect: Rect,
    center: Pos2,
    ppp: f32,
    hold_frac: f32,
    locked: bool,
    tag: &str,
    pulse_t: f64,
) {
    let clipped = painter.with_clip_rect(safe_rect);
    let accent = if locked { TARGET_GREEN } else { TARGET_RED };
    let glow_stroke = Stroke::new((8.0 / ppp).max(3.5), c_alpha(accent, if locked { 110 } else { 105 }));
    let core_stroke = Stroke::new((2.6 / ppp).max(1.3), if locked { Color32::WHITE } else { accent });
    let inner = safe_rect.shrink(glow_stroke.width * 0.5);
    if !inner.is_positive() {
        return;
    }
    let arm = (CROSS_ARM_PX + 4.0) / ppp;
    let gap = CROSS_GAP_PX / ppp;
    let ring = (CROSS_RING_PX + 8.0) / ppp;
    let outer_ring = ring + 8.0 / ppp;

    // Gentle breathing outer halo when waiting; tight steady ring when locked
    let breathe = if locked { 0.0 } else { 0.5 + 0.5 * (pulse_t * 3.0).sin() as f32 };
    let halo_r = outer_ring + (breathe * 5.0) / ppp;
    clipped.circle_stroke(center, halo_r, Stroke::new((2.0 / ppp).max(1.2), c_alpha(accent, if locked { 210 } else { (95.0 + 75.0 * breathe) as u8 })));
    clipped.circle_stroke(center, ring, Stroke::new((2.0 / ppp).max(1.2), c_alpha(accent, 230)));

    // Radial hold-to-lock arc right around the target reticle
    if locked && hold_frac > 0.01 {
        let start = -std::f32::consts::FRAC_PI_2;
        let end = start + std::f32::consts::TAU * hold_frac.clamp(0.0, 1.0);
        draw_arc(&clipped, center, outer_ring, start, end, Stroke::new((7.0 / ppp).max(3.0), c_alpha(TARGET_GREEN, 95)));
        draw_arc(&clipped, center, outer_ring, start, end, Stroke::new((3.4 / ppp).max(1.8), TARGET_GREEN));
    }

    // Crisp broken crosshair arms (luminous halo + high-contrast core)
    for stroke in [glow_stroke, core_stroke] {
        draw_bounded_arm(&clipped, inner, Pos2::new(center.x - arm, center.y), Pos2::new(center.x - gap, center.y), stroke);
        draw_bounded_arm(&clipped, inner, Pos2::new(center.x + gap, center.y), Pos2::new(center.x + arm, center.y), stroke);
        draw_bounded_arm(&clipped, inner, Pos2::new(center.x, center.y - arm), Pos2::new(center.x, center.y - gap), stroke);
        draw_bounded_arm(&clipped, inner, Pos2::new(center.x, center.y + gap), Pos2::new(center.x, center.y + arm), stroke);
    }
    clipped.circle_filled(center, (2.6 / ppp).max(1.4), if locked { TARGET_GREEN } else { Color32::WHITE });

    // Compact optical tag neatly tucked beside the reticle inside safe_rect
    if !tag.is_empty() {
        let font = egui::FontId::monospace((14.0 / ppp).clamp(10.0, 15.0));
        let galley = clipped.layout_no_wrap(tag.to_string(), font, accent);
        let sz = galley.size();
        if sz.x <= inner.width() && sz.y <= inner.height() {
            let pad = (outer_ring + 8.0 / ppp).max(18.0 / ppp);
            let mut x = center.x + pad * 0.65;
            if x + sz.x > inner.max.x {
                x = center.x - pad * 0.65 - sz.x;
            }
            let mut y = center.y - pad * 0.65 - sz.y;
            if y < inner.min.y {
                y = center.y + pad * 0.65;
            }
            let pos = Pos2::new(x.clamp(inner.min.x, inner.max.x - sz.x), y.clamp(inner.min.y, inner.max.y - sz.y));
            clipped.galley(pos, galley, accent);
        }
    }
}

fn draw_disc_checks(painter: &egui::Painter, safe_rect: Rect, cal: &Calibration, discs: &[Disk], window: (u32, u32), ppp: f32) {
    let clipped = painter.with_clip_rect(safe_rect);
    let glow = Stroke::new((6.0 / ppp).max(2.5), c_alpha(EMERALD, 80));
    let core = Stroke::new((2.5 / ppp).max(1.2), Color32::WHITE);
    let inner = safe_rect.shrink(glow.width * 0.5);
    if !inner.is_positive() {
        return;
    }
    let arm = DISC_CROSS_PX / ppp;
    let font = egui::FontId::monospace((16.0 / ppp).clamp(11.0, 18.0));
    for d in discs {
        let q = to_points(projector::project(&cal.matrix, window, d.center), window, ppp);
        if !safe_rect.expand(arm).contains(q) {
            continue;
        }
        clipped.circle_stroke(q, 16.0 / ppp, Stroke::new((1.8 / ppp).max(1.0), EMERALD));
        for stroke in [glow, core] {
            draw_bounded_arm(&clipped, inner, Pos2::new(q.x - arm, q.y), Pos2::new(q.x + arm, q.y), stroke);
            draw_bounded_arm(&clipped, inner, Pos2::new(q.x, q.y - arm), Pos2::new(q.x, q.y + arm), stroke);
        }
        let galley = clipped.layout_no_wrap("DISC LOCKED".into(), font.clone(), EMERALD_SOFT);
        let sz = galley.size();
        if sz.x <= inner.width() && sz.y <= inner.height() {
            let pad = 12.0 / ppp;
            let mut x = q.x + pad;
            if x + sz.x > inner.max.x {
                x = q.x - pad - sz.x;
            }
            let mut y = q.y + pad;
            if y + sz.y > inner.max.y {
                y = q.y - pad - sz.y;
            }
            let pos = Pos2::new(x.clamp(inner.min.x, inner.max.x - sz.x), y.clamp(inner.min.y, inner.max.y - sz.y));
            clipped.galley(pos, galley, EMERALD_SOFT);
        }
    }
}

fn draw_safe_border(
    painter: &egui::Painter,
    safe_rect: Rect,
    ppp: f32,
    selected_edge: Option<usize>,
    area_px: (f64, f64, f64, f64),
    show_labels: bool,
) {
    let clipped = painter.with_clip_rect(safe_rect);
    let glow_w = (6.0 / ppp).max(3.0);
    let border_w = (2.0 / ppp).max(1.2);
    clipped.rect_stroke(safe_rect, 0.0, Stroke::new(glow_w, c_alpha(CYAN, 55)), StrokeKind::Inside);
    clipped.rect_stroke(safe_rect, 0.0, Stroke::new(border_w, Color32::WHITE), StrokeKind::Inside);

    // Subtle interior precision grid ticks (pure aesthetic optical bench feel)
    let thirds_col = c_alpha(CYAN, 38);
    for k in 1..3 {
        let t = k as f32 / 3.0;
        let x = safe_rect.min.x + safe_rect.width() * t;
        let y = safe_rect.min.y + safe_rect.height() * t;
        let tick = 10.0 / ppp;
        clipped.line_segment([Pos2::new(x, safe_rect.min.y), Pos2::new(x, safe_rect.min.y + tick)], Stroke::new(1.0, thirds_col));
        clipped.line_segment([Pos2::new(x, safe_rect.max.y), Pos2::new(x, safe_rect.max.y - tick)], Stroke::new(1.0, thirds_col));
        clipped.line_segment([Pos2::new(safe_rect.min.x, y), Pos2::new(safe_rect.min.x + tick, y)], Stroke::new(1.0, thirds_col));
        clipped.line_segment([Pos2::new(safe_rect.max.x, y), Pos2::new(safe_rect.max.x - tick, y)], Stroke::new(1.0, thirds_col));
    }

    // Highlight active edge in precision amber with inward glow
    if let Some(edge) = selected_edge {
        let hi_w = (4.0 / ppp).max(2.0);
        let half = hi_w * 0.5;
        let inner = safe_rect.shrink(half);
        if inner.is_positive() {
            let (seg, band) = match edge {
                0 => (
                    [Pos2::new(inner.min.x, safe_rect.min.y), Pos2::new(inner.min.x, safe_rect.max.y)],
                    Rect::from_min_max(safe_rect.min, Pos2::new((safe_rect.min.x + 18.0 / ppp).min(safe_rect.max.x), safe_rect.max.y)),
                ),
                1 => (
                    [Pos2::new(safe_rect.min.x, inner.min.y), Pos2::new(safe_rect.max.x, inner.min.y)],
                    Rect::from_min_max(safe_rect.min, Pos2::new(safe_rect.max.x, (safe_rect.min.y + 18.0 / ppp).min(safe_rect.max.y))),
                ),
                2 => (
                    [Pos2::new(inner.max.x, safe_rect.min.y), Pos2::new(inner.max.x, safe_rect.max.y)],
                    Rect::from_min_max(Pos2::new((safe_rect.max.x - 18.0 / ppp).max(safe_rect.min.x), safe_rect.min.y), safe_rect.max),
                ),
                _ => (
                    [Pos2::new(safe_rect.min.x, inner.max.y), Pos2::new(safe_rect.max.x, inner.max.y)],
                    Rect::from_min_max(Pos2::new(safe_rect.min.x, (safe_rect.max.y - 18.0 / ppp).max(safe_rect.min.y)), safe_rect.max),
                ),
            };
            clipped.rect_filled(band, 0.0, c_alpha(AMBER, 28));
            clipped.line_segment(seg, Stroke::new(hi_w, AMBER));
        }
    }

    let inner = safe_rect.shrink(border_w * 0.5);
    if inner.is_positive() {
        let tick = (34.0 / ppp).min(safe_rect.width() * 0.18).min(safe_rect.height() * 0.18);
        draw_corner_brackets(&clipped, inner, tick, Stroke::new((3.5 / ppp).max(2.0), CYAN));
    }

    if show_labels && safe_rect.width() > 160.0 / ppp && safe_rect.height() > 100.0 / ppp {
        let font = egui::FontId::monospace((14.0 / ppp).clamp(11.0, 16.0));
        let pad = 12.0 / ppp;
        let edge_col = |idx: usize| if selected_edge == Some(idx) { AMBER } else { c_alpha(CYAN_SOFT, 190) };
        clipped.text(Pos2::new(safe_rect.min.x + pad, safe_rect.center().y), egui::Align2::LEFT_CENTER, "L", font.clone(), edge_col(0));
        clipped.text(Pos2::new(safe_rect.max.x - pad, safe_rect.center().y), egui::Align2::RIGHT_CENTER, "R", font.clone(), edge_col(2));
        clipped.text(Pos2::new(safe_rect.center().x, safe_rect.min.y + pad), egui::Align2::CENTER_TOP, "T", font.clone(), edge_col(1));
        clipped.text(Pos2::new(safe_rect.center().x, safe_rect.max.y - pad), egui::Align2::CENTER_BOTTOM, "B", font.clone(), edge_col(3));
        // Subtle center reticle + resolution tag
        let c = safe_rect.center();
        let ch = 12.0 / ppp;
        clipped.line_segment([Pos2::new(c.x - ch, c.y), Pos2::new(c.x + ch, c.y)], Stroke::new(1.0, c_alpha(CYAN, 110)));
        clipped.line_segment([Pos2::new(c.x, c.y - ch), Pos2::new(c.x, c.y + ch)], Stroke::new(1.0, c_alpha(CYAN, 110)));
        let (x0, y0, x1, y1) = area_px;
        let label = format!("ACTIVE BOUNDS  {:.0} × {:.0} px", (x1 - x0).max(0.0), (y1 - y0).max(0.0));
        clipped.text(c + Vec2::new(0.0, 20.0 / ppp), egui::Align2::CENTER_TOP, label, font, c_alpha(TEXT_MID, 200));
    }
}

/// Draws the projector-only output: pure black everywhere outside `SafeArea`, bounded precision optics strictly inside.
pub fn draw_projector_output(ui: &mut Ui, s: &Setup, selected_edge: Option<usize>) {
    let (window, ppp) = (s.window, ui.ctx().pixels_per_point());
    let full = ui.ctx().viewport_rect();
    let target = s.target();
    let pulse_t = ui.input(|i| i.time);
    let Step::Projector(p) = &s.step else { return };
    egui::CentralPanel::default().frame(egui::Frame::NONE.fill(Color32::BLACK)).show(ui, |ui| {
        let painter = ui.painter();
        painter.rect_filled(full, 0.0, Color32::BLACK);
        let safe_rect = safe_rect_points(s.area, window, ppp, full);
        if p.fitting_area {
            draw_safe_border(painter, safe_rect, ppp, selected_edge, s.area.to_pixels(window), true);
        } else if p.background_frames < NUM_BACKGROUND_FRAMES {
            let clipped = painter.with_clip_rect(safe_rect);
            draw_corner_brackets(&clipped, safe_rect.shrink(1.0), (26.0 / ppp).min(safe_rect.width() * 0.15), Stroke::new((2.0 / ppp).max(1.0), c_alpha(CYAN, 90)));
            // Subtle bottom progress hairline strictly inside safe_rect
            let frac = (p.background_frames as f32 / NUM_BACKGROUND_FRAMES as f32).clamp(0.0, 1.0);
            let bar_y = safe_rect.max.y - 3.0 / ppp;
            clipped.line_segment([Pos2::new(safe_rect.min.x, bar_y), Pos2::new(safe_rect.max.x, bar_y)], Stroke::new((2.0 / ppp).max(1.0), c_alpha(CYAN, 35)));
            clipped.line_segment(
                [Pos2::new(safe_rect.min.x, bar_y), Pos2::new(safe_rect.min.x + safe_rect.width() * frac, bar_y)],
                Stroke::new((2.5 / ppp).max(1.5), CYAN),
            );
        } else if let Some((i, cross)) = target {
            let clipped = painter.with_clip_rect(safe_rect);
            draw_corner_brackets(&clipped, safe_rect.shrink(1.0), (18.0 / ppp).min(safe_rect.width() * 0.12), Stroke::new((1.5 / ppp).max(1.0), c_alpha(CYAN, 65)));
            let c = to_points(cross, window, ppp);
            let round = if i < ROUND { 1 } else { 2 };
            let locked = target_locked(p);
            let tag = format!("R{round} · {}/{} {}", i % ROUND + 1, ROUND, if locked { "LOCKED" } else { "ALIGN" });
            let hold_frac = if locked { (p.held() / HOLD_SECONDS) as f32 } else { 0.0 };
            draw_bounded_crosshair_rich(painter, safe_rect, c, ppp, hold_frac, locked, &tag, pulse_t);
        } else if let Some(cal) = &p.result {
            let clipped = painter.with_clip_rect(safe_rect);
            draw_corner_brackets(&clipped, safe_rect.shrink(1.0), (20.0 / ppp).min(safe_rect.width() * 0.12), Stroke::new((1.5 / ppp).max(1.0), c_alpha(EMERALD, 90)));
            draw_disc_checks(painter, safe_rect, cal, &p.discs, window, ppp);
        }
    });
}

fn adjust_edge(area: &mut SafeArea, edge: usize, delta: f64) {
    match edge {
        0 => area.set_left(area.left + delta),
        1 => area.set_top(area.top + delta),
        2 => area.set_right(area.right + delta),
        _ => area.set_bottom(area.bottom + delta),
    }
}

fn handle_fit_area_keys(ui: &Ui, s: &mut Setup, v: &mut View, skip_arrows: bool) {
    let (tab, left, right, up, down, shift) = ui.input(|i| {
        (
            i.key_pressed(Key::Tab),
            i.key_pressed(Key::ArrowLeft),
            i.key_pressed(Key::ArrowRight),
            i.key_pressed(Key::ArrowUp),
            i.key_pressed(Key::ArrowDown),
            i.modifiers.shift,
        )
    });
    if tab {
        v.selected_edge = (v.selected_edge + 1) % 4;
    }
    if skip_arrows {
        return;
    }
    let step = if shift { AREA_KEY_SHIFT_STEP } else { AREA_KEY_STEP };
    let delta = match v.selected_edge {
        0 | 2 if left => -step,
        0 | 2 if right => step,
        1 | 3 if up => -step,
        1 | 3 if down => step,
        _ => 0.0,
    };
    if delta != 0.0 {
        let mut area = s.area;
        adjust_edge(&mut area, v.selected_edge, delta);
        if area != s.area {
            s.set_area(area);
            s.save_area();
        }
    }
}

fn draw_area_controls(ui: &mut Ui, s: &mut Setup, v: &mut View, compact: bool, body_size: f32) -> (bool, bool, bool) {
    let mut confirm = false;
    let mut reset = false;
    let mut slider_changed = false;
    let mut save_now = false;
    let window = s.window;
    let (x0, y0, x1, y1) = s.area.to_pixels(window);
    let bounds = if window.0 > 0 && window.1 > 0 {
        format!("x {x0:.0}..{x1:.0} ({:.0} px)  ·  y {y0:.0}..{y1:.0} ({:.0} px)", x1 - x0, y1 - y0)
    } else {
        format!("L {:.1}%  ·  T {:.1}%  ·  R {:.1}%  ·  B {:.1}%", s.area.left * 100.0, s.area.top * 100.0, s.area.right * 100.0, s.area.bottom * 100.0)
    };
    ui.label(RichText::new(bounds).size((body_size - 2.0).max(11.5)).monospace().color(CYAN_SOFT));

    let slider_w = if compact {
        (ui.available_width() - 255.0).clamp(85.0, 190.0)
    } else {
        (ui.available_width() - 295.0).clamp(110.0, 225.0)
    };
    ui.spacing_mut().slider_width = slider_w;
    let mut area = s.area;
    let rows: [(usize, &str, f64, f64, f64, f64); 4] = [
        (0, "Left", area.left, 0.0, (area.right - projector::MIN_SAFE_SPAN).max(0.0), x0),
        (1, "Top", area.top, 0.0, (area.bottom - projector::MIN_SAFE_SPAN).max(0.0), y0),
        (2, "Right", area.right, (area.left + projector::MIN_SAFE_SPAN).min(1.0), 1.0, x1),
        (3, "Bottom", area.bottom, (area.top + projector::MIN_SAFE_SPAN).min(1.0), 1.0, y1),
    ];
    egui::Grid::new("safe_area_edges").spacing(Vec2::new(if compact { 6.0 } else { 8.0 }, if compact { 5.0 } else { 8.0 })).show(
        ui,
        |ui| {
            for (idx, name, val, min, max, px) in rows {
                let selected = v.selected_edge == idx;
                let edge_btn = egui::Button::new(RichText::new(name).size(body_size - 0.5).strong().color(if selected { AMBER } else { TEXT_HI }))
                    .fill(if selected { c_alpha(AMBER, 34) } else { BG_WELL })
                    .stroke(Stroke::new(1.0, if selected { AMBER } else { BORDER_SUBTLE }))
                    .corner_radius(egui::CornerRadius::same(7))
                    .min_size(Vec2::new(if compact { 62.0 } else { 70.0 }, 0.0));
                if ui.add(edge_btn).clicked() {
                    v.selected_edge = idx;
                }
                let mut cur = val;
                let resp = ui.add(egui::Slider::new(&mut cur, min..=max).trailing_fill(true).show_value(false));
                if resp.gained_focus() || resp.drag_started() || resp.clicked() {
                    v.selected_edge = idx;
                }
                if resp.changed() && (cur - val).abs() > 1e-6 {
                    match idx {
                        0 => area.set_left(cur),
                        1 => area.set_top(cur),
                        2 => area.set_right(cur),
                        _ => area.set_bottom(cur),
                    }
                    slider_changed = true;
                    if !resp.dragged() {
                        save_now = true;
                    }
                }
                if resp.drag_stopped() {
                    save_now = true;
                }
                if ui.small_button(RichText::new("−").size(body_size)).clicked() {
                    v.selected_edge = idx;
                    adjust_edge(&mut area, idx, -AREA_BTN_STEP);
                    save_now = true;
                }
                if ui.small_button(RichText::new("+").size(body_size)).clicked() {
                    v.selected_edge = idx;
                    adjust_edge(&mut area, idx, AREA_BTN_STEP);
                    save_now = true;
                }
                let readout = if window.0 > 0 && window.1 > 0 {
                    format!("{px:>4.0}px ({:.1}%)", cur * 100.0)
                } else {
                    format!("{:.1}%", cur * 100.0)
                };
                ui.label(RichText::new(readout).size((body_size - 2.0).max(11.0)).monospace().color(if selected { AMBER } else { TEXT_MID }));
                ui.end_row();
            }
        },
    );
    if area != s.area {
        s.set_area(area);
    }
    if save_now {
        s.save_area();
    }
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        let confirm_btn = if compact {
            primary_button_small("Looks good, start calibration", body_size + 1.0)
        } else {
            primary_button("Looks good, start calibration  >")
        };
        if ui.add(confirm_btn).clicked() {
            confirm = true;
        }
        if ui.add(if compact { egui::Button::new(RichText::new("Reset").size(body_size)) } else { ghost_button("Reset") }).clicked() {
            reset = true;
        }
    });
    if !compact {
        ui.add_space(4.0);
        keycap_hints(ui, &[("Tab", "next edge"), ("Arrows", "nudge"), ("Shift+Arrows", "coarse"), ("Esc", "back to box")]);
    }
    (confirm, reset, slider_changed)
}

fn disc_status(p: &ProjectorStep) -> String {
    let across = 2.0 * DISK_RADIUS;
    match p.discs.len() {
        _ if p.too_low => format!("Raise the disc higher — need at least {RISE_CM:.0} cm above Round 1."),
        0 => format!("No disc detected — hold a flat {across:.0} cm disc level over the red target."),
        1 if p.last.is_some() => "Point saved! Move the disc onto the next red target.".into(),
        1 if p.held() > 0.0 => format!("Target locked — hold steady ({:.1} / {HOLD_SECONDS:.0} s)", p.held()),
        1 => "Disc locked — hold steady to capture.".into(),
        n => format!("{n} discs visible — keep only one disc above the sand."),
    }
}

/// Interactive drag-enabled projector safe-area preview (with 4x3 target preview dots).
fn draw_area_preview_interactive(ui: &mut Ui, s: &mut Setup, v: &mut View) -> bool {
    let window = s.window;
    let aspect = if window.0 > 0 && window.1 > 0 { (window.0 as f32 / window.1 as f32).clamp(1.0, 2.2) } else { 1.6 };
    let w = ui.available_width().min(520.0).max(200.0);
    let size = Vec2::new(w, w / aspect);
    let (rect, _) = ui.vertical_centered(|ui| ui.allocate_exact_size(size, Sense::hover())).inner;
    let mut area = s.area.clamped();
    let mut changed = false;
    let mut save_now = false;

    let inner = Rect::from_min_max(
        Pos2::new(rect.min.x + rect.width() * area.left as f32, rect.min.y + rect.height() * area.top as f32),
        Pos2::new(rect.min.x + rect.width() * area.right as f32, rect.min.y + rect.height() * area.bottom as f32),
    );
    let hit_pad = 12.0;
    let handles = [
        (0, Rect::from_min_max(Pos2::new(inner.min.x - hit_pad, inner.min.y + 8.0), Pos2::new(inner.min.x + hit_pad, inner.max.y - 8.0)), egui::CursorIcon::ResizeHorizontal),
        (1, Rect::from_min_max(Pos2::new(inner.min.x + 8.0, inner.min.y - hit_pad), Pos2::new(inner.max.x - 8.0, inner.min.y + hit_pad)), egui::CursorIcon::ResizeVertical),
        (2, Rect::from_min_max(Pos2::new(inner.max.x - hit_pad, inner.min.y + 8.0), Pos2::new(inner.max.x + hit_pad, inner.max.y - 8.0)), egui::CursorIcon::ResizeHorizontal),
        (3, Rect::from_min_max(Pos2::new(inner.min.x + 8.0, inner.max.y - hit_pad), Pos2::new(inner.max.x - 8.0, inner.max.y + hit_pad)), egui::CursorIcon::ResizeVertical),
    ];
    for (idx, hr, cursor) in handles {
        let resp = ui.interact(hr, ui.scope_id().with("preview_edge").with(idx), Sense::drag());
        if resp.hovered() || resp.dragged() {
            ui.ctx().set_cursor_icon(cursor);
        }
        if resp.drag_started() || resp.clicked() {
            v.selected_edge = idx;
        }
        if resp.dragged() {
            if let Some(pos) = resp.interact_pointer_pos() {
                match idx {
                    0 => area.set_left(((pos.x - rect.min.x) / rect.width()) as f64),
                    1 => area.set_top(((pos.y - rect.min.y) / rect.height()) as f64),
                    2 => area.set_right(((pos.x - rect.min.x) / rect.width()) as f64),
                    _ => area.set_bottom(((pos.y - rect.min.y) / rect.height()) as f64),
                }
                changed = true;
            }
        }
        if resp.drag_stopped() {
            save_now = true;
        }
    }

    let p = ui.painter();
    p.rect_filled(rect, 8.0, Color32::BLACK);
    p.rect_stroke(rect, 8.0, Stroke::new(1.2, BORDER_STRONG), StrokeKind::Inside);

    let inner = Rect::from_min_max(
        Pos2::new(rect.min.x + rect.width() * area.left as f32, rect.min.y + rect.height() * area.top as f32),
        Pos2::new(rect.min.x + rect.width() * area.right as f32, rect.min.y + rect.height() * area.bottom as f32),
    );
    p.rect_filled(inner, 0.0, c_alpha(CYAN_DEEP, 28));
    p.rect_stroke(inner, 0.0, Stroke::new(1.8, CYAN), StrokeKind::Inside);
    draw_corner_brackets(p, inner, 14.0, Stroke::new(2.5, Color32::WHITE));

    // Preview all 12 calibration target nodes inside the safe area
    for yi in 0..GRID.1 {
        for xi in 0..GRID.0 {
            let tx = inner.min.x + inner.width() * ((xi + 1) as f32 / (GRID.0 + 1) as f32);
            let ty = inner.min.y + inner.height() * ((yi + 1) as f32 / (GRID.1 + 1) as f32);
            p.circle_filled(Pos2::new(tx, ty), 2.5, c_alpha(CYAN_SOFT, 160));
        }
    }

    // Highlight selected edge on preview
    let hi_seg = match v.selected_edge {
        0 => [Pos2::new(inner.min.x, inner.min.y), Pos2::new(inner.min.x, inner.max.y)],
        1 => [Pos2::new(inner.min.x, inner.min.y), Pos2::new(inner.max.x, inner.min.y)],
        2 => [Pos2::new(inner.max.x, inner.min.y), Pos2::new(inner.max.x, inner.max.y)],
        _ => [Pos2::new(inner.min.x, inner.max.y), Pos2::new(inner.max.x, inner.max.y)],
    };
    p.line_segment(hi_seg, Stroke::new(3.0, AMBER));

    // Grab handles on midpoints of each edge
    for (idx, mid) in [
        (0, Pos2::new(inner.min.x, inner.center().y)),
        (1, Pos2::new(inner.center().x, inner.min.y)),
        (2, Pos2::new(inner.max.x, inner.center().y)),
        (3, Pos2::new(inner.center().x, inner.max.y)),
    ] {
        let col = if v.selected_edge == idx { AMBER } else { CYAN_SOFT };
        p.circle_filled(mid, 5.0, BG_VOID);
        p.circle_stroke(mid, 5.0, Stroke::new(2.0, col));
    }

    if changed {
        s.set_area(area);
    }
    if save_now {
        s.save_area();
    }
    changed
}

/// Visual 4x3 calibration node map showing live progress for both Round 1 (inner dot) and Round 2 (outer ring).
fn draw_point_matrix(ui: &mut Ui, p: &ProjectorStep, area: SafeArea, window: (u32, u32), active_idx: Option<usize>, pulse_t: f64) {
    let aspect = if window.0 > 0 && window.1 > 0 { (window.0 as f32 / window.1 as f32).clamp(1.0, 2.2) } else { 1.6 };
    let w = ui.available_width().min(500.0).max(200.0);
    let (rect, _) = ui.vertical_centered(|ui| ui.allocate_exact_size(Vec2::new(w, w / aspect), Sense::hover())).inner;
    let painter = ui.painter();
    painter.rect_filled(rect, 10.0, Color32::BLACK);
    painter.rect_stroke(rect, 10.0, Stroke::new(1.0, BORDER_STRONG), StrokeKind::Inside);

    let a = area.clamped();
    let safe = Rect::from_min_max(
        Pos2::new(rect.min.x + rect.width() * a.left as f32, rect.min.y + rect.height() * a.top as f32),
        Pos2::new(rect.min.x + rect.width() * a.right as f32, rect.min.y + rect.height() * a.bottom as f32),
    );
    painter.rect_filled(safe, 2.0, c_alpha(CYAN_DEEP, 18));
    draw_corner_brackets(painter, safe, 12.0, Stroke::new(1.5, c_alpha(CYAN, 150)));

    let breathe = 0.5 + 0.5 * (pulse_t * 4.0).sin() as f32;
    for yi in 0..GRID.1 {
        for xi in 0..GRID.0 {
            let k = yi * GRID.0 + xi;
            let cx = safe.min.x + safe.width() * ((xi + 1) as f32 / (GRID.0 + 1) as f32);
            // Invert y visually so row 0 matches bottom-of-projector OpenGL convention
            let cy = safe.max.y - safe.height() * ((yi + 1) as f32 / (GRID.1 + 1) as f32);
            let pos = Pos2::new(cx, cy);
            let r1_done = p.points.get(k).is_some_and(Option::is_some);
            let r2_done = p.points.get(k + ROUND).is_some_and(Option::is_some);
            let is_r1_now = active_idx == Some(k);
            let is_r2_now = active_idx == Some(k + ROUND);

            if is_r1_now || is_r2_now {
                let col = if target_locked(p) { TARGET_GREEN } else { TARGET_RED };
                painter.circle_filled(pos, 15.0 + 4.0 * breathe, c_alpha(col, 48));
                painter.circle_stroke(pos, 13.0 + 3.0 * breathe, Stroke::new(1.8, col));
            }
            // Round 2 outer ring
            painter.circle_stroke(
                pos,
                10.5,
                Stroke::new(2.0, if r2_done { EMERALD } else if is_r2_now { if target_locked(p) { TARGET_GREEN } else { TARGET_RED } } else { BORDER_STRONG }),
            );
            // Round 1 inner dot
            painter.circle_filled(
                pos,
                5.5,
                if r1_done { EMERALD } else if is_r1_now { if target_locked(p) { TARGET_GREEN } else { TARGET_RED } } else { Color32::from_rgb(35, 48, 72) },
            );
            painter.text(pos + Vec2::new(0.0, 18.0), egui::Align2::CENTER_CENTER, (k + 1).to_string(), egui::FontId::monospace(9.5), TEXT_DIM);
        }
    }
}

/// Visual 4x3 accuracy heatmap for the post-calibration result screen.
fn draw_error_heatmap(ui: &mut Ui, cal: &Calibration, area: SafeArea, window: (u32, u32)) {
    let aspect = if window.0 > 0 && window.1 > 0 { (window.0 as f32 / window.1 as f32).clamp(1.0, 2.2) } else { 1.6 };
    let w = ui.available_width().min(360.0).max(200.0);
    let (rect, _) = ui.vertical_centered(|ui| ui.allocate_exact_size(Vec2::new(w, w / aspect), Sense::hover())).inner;
    let painter = ui.painter();
    painter.rect_filled(rect, 10.0, Color32::BLACK);
    painter.rect_stroke(rect, 10.0, Stroke::new(1.0, BORDER_STRONG), StrokeKind::Inside);

    let a = area.clamped();
    let safe = Rect::from_min_max(
        Pos2::new(rect.min.x + rect.width() * a.left as f32, rect.min.y + rect.height() * a.top as f32),
        Pos2::new(rect.min.x + rect.width() * a.right as f32, rect.min.y + rect.height() * a.bottom as f32),
    );
    painter.rect_filled(safe, 2.0, c_alpha(CYAN_DEEP, 14));
    draw_corner_brackets(painter, safe, 12.0, Stroke::new(1.5, c_alpha(EMERALD, 140)));

    for yi in 0..GRID.1 {
        for xi in 0..GRID.0 {
            let k = yi * GRID.0 + xi;
            let cx = safe.min.x + safe.width() * ((xi + 1) as f32 / (GRID.0 + 1) as f32);
            let cy = safe.max.y - safe.height() * ((yi + 1) as f32 / (GRID.1 + 1) as f32);
            let pos = Pos2::new(cx, cy);
            let e1 = cal.errors.get(k).copied().unwrap_or(f64::NAN);
            let e2 = cal.errors.get(k + ROUND).copied().unwrap_or(f64::NAN);
            let worst = e1.max(e2);
            let c1 = verdict_color(e1);
            let c2 = verdict_color(e2);
            painter.circle_filled(pos, 15.0, c_alpha(verdict_color(worst), 32));
            painter.circle_stroke(pos, 12.0, Stroke::new(2.4, c2));
            painter.circle_filled(pos, 6.5, c1);
            painter.text(pos + Vec2::new(0.0, 20.0), egui::Align2::CENTER_CENTER, format!("{worst:.1}"), egui::FontId::monospace(10.0), verdict_color(worst));
        }
    }
}

fn draw_rise_meter(ui: &mut Ui, rise_cm: Option<f64>) {
    well_frame().show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("HEIGHT ABOVE ROUND 1").size(11.0).strong().color(AMBER));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let txt = rise_cm.map_or_else(|| "—".into(), |h| format!("+{h:.1} cm  (min {RISE_CM:.0} cm)"));
                let col = rise_cm.map_or(TEXT_DIM, |h| if h >= RISE_CM { EMERALD } else { AMBER });
                ui.label(RichText::new(txt).size(13.0).monospace().strong().color(col));
            });
        });
        let (bar, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 12.0), Sense::hover());
        let p = ui.painter();
        p.rect_filled(bar, 6.0, BG_CARD);
        let max_cm = 24.0f32;
        let thresh_x = bar.min.x + bar.width() * (RISE_CM as f32 / max_cm);
        if let Some(h) = rise_cm {
            let frac = (h as f32 / max_cm).clamp(0.0, 1.0);
            let col = if h >= RISE_CM { EMERALD } else { AMBER };
            p.rect_filled(Rect::from_min_max(bar.min, Pos2::new(bar.min.x + bar.width() * frac, bar.max.y)), 6.0, col);
        }
        p.line_segment([Pos2::new(thresh_x, bar.min.y - 2.0), Pos2::new(thresh_x, bar.max.y + 2.0)], Stroke::new(2.0, Color32::WHITE));
    });
}

fn draw_projector_phase_pills(ui: &mut Ui, phase: ProjectorPhase, done_count: usize) {
    let items = [
        (ProjectorPhase::FitArea, "Fit Bounds"),
        (ProjectorPhase::Background, "Scan Empty Box"),
        (ProjectorPhase::Collect, "24 Targets"),
        (ProjectorPhase::Result, "Verify & Save"),
    ];
    let cur_i = items.iter().position(|(ph, _)| *ph == phase).unwrap_or(0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        for (i, (ph, label)) in items.iter().enumerate() {
            let active = *ph == phase;
            let done = i < cur_i;
            let text = if *ph == ProjectorPhase::Collect && active {
                format!("{label} ({done_count}/{})", 2 * ROUND)
            } else {
                label.to_string()
            };
            let color = if active { CYAN } else if done { EMERALD } else { TEXT_DIM };
            egui::Frame::NONE
                .fill(c_alpha(color, 34))
                .stroke(Stroke::new(1.0, c_alpha(color, 130)))
                .corner_radius(egui::CornerRadius::same(255))
                .inner_margin(egui::Margin::symmetric(10, 3))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        if done {
                            let (r, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
                            draw_check_icon(ui.painter(), r.center(), 11.0, Stroke::new(1.8, color));
                        }
                        ui.label(RichText::new(text).size(12.5).strong().color(color));
                    });
                });
        }
    });
}

fn projector_page(ui: &mut Ui, s: &mut Setup, v: &mut View) {
    if v.dual_projector {
        draw_projector_controls(ui, s, v);
    } else {
        draw_projector_single(ui, s, v);
    }
}

/// Dual-screen Mission Control deck: stays on the laptop screen while the projector shows pure black + precision optics.
fn draw_projector_controls(ui: &mut Ui, s: &mut Setup, v: &mut View) {
    let [space, backspace, escape] = ui.input(|i| [Key::Space, Key::Backspace, Key::Escape].map(|k| i.key_pressed(k)));
    let pulse_t = ui.input(|i| i.time);
    let target = s.target();
    let mut action: Option<fn(&mut Setup)> = None;
    let mut redo = None;
    let (phase, fitting, bg_frames, saved, note_text, result_rms, done_count) = match &s.step {
        Step::Projector(p) => (p.phase(), p.fitting_area, p.background_frames, p.saved, p.note.clone(), p.result.as_ref().map(|c| c.rms), p.completed_count()),
        _ => return,
    };
    let screen_desc = match (s.monitor.is_empty(), s.window) {
        (false, (w, h)) if w > 0 && h > 0 => format!("{}  ·  {w} × {h} px", s.monitor),
        (false, _) => s.monitor.clone(),
        (true, _) => "Projector output".into(),
    };
    let sub_bar = egui::Frame::NONE
        .fill(BG_VOID)
        .stroke(Stroke::new(1.0, BORDER_SUBTLE))
        .inner_margin(egui::Margin::symmetric(24, 10));
    egui::Panel::top("projector_header").frame(sub_bar).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            draw_projector_phase_pills(ui, phase, done_count);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !fitting && ui.add(ghost_button("Adjust Bounds")).clicked() {
                    action = Some(Setup::open_fit_area);
                }
                if ui.add(ghost_button("< Box")).clicked() {
                    action = Some(Setup::open_box);
                }
                ui.label(RichText::new(screen_desc).size(13.0).monospace().color(TEXT_DIM));
            });
        });
    });

    let mut slider_changed = false;
    egui::CentralPanel::default().frame(egui::Frame::NONE.fill(BG_VOID).inner_margin(egui::Margin::symmetric(24, 18))).show(ui, |ui| {
        egui::ScrollArea::vertical().show(ui, |ui| {
            if fitting {
                ui.label(RichText::new("OPTICAL SAFE AREA").size(12.0).strong().color(CYAN));
                ui.label(RichText::new("Fit the laser border inside your sand walls").size(26.0).strong().color(TEXT_HI));
                ui.label(RichText::new("Drag edges directly on the preview below or use the sliders. Everything outside stays pure black on the projector.").size(15.0).color(TEXT_MID));
                ui.add_space(12.0);
                ui.columns(2, |cols| {
                    card_frame().show(&mut cols[0], |ui| {
                        ui.label(RichText::new("DRAG EDGES").size(11.0).strong().color(CYAN));
                        ui.add_space(6.0);
                        if draw_area_preview_interactive(ui, s, v) {
                            slider_changed = true;
                        }
                    });
                    card_frame().show(&mut cols[1], |ui| {
                        ui.label(RichText::new("EDGE OFFSETS").size(11.0).strong().color(CYAN));
                        ui.add_space(6.0);
                        let (confirm, reset, sc) = draw_area_controls(ui, s, v, false, 16.0);
                        slider_changed |= sc;
                        if confirm {
                            action = Some(Setup::confirm_area);
                        } else if reset {
                            action = Some(Setup::reset_area);
                        }
                    });
                });
                if note_text.is_some() {
                    ui.add_space(10.0);
                    note_banner(ui, &note_text, ROSE);
                }
                return;
            }
            let Step::Projector(p) = &s.step else { return };
            if bg_frames < NUM_BACKGROUND_FRAMES {
                let frac = bg_frames as f32 / NUM_BACKGROUND_FRAMES as f32;
                ui.vertical_centered(|ui| {
                    ui.add_space(28.0);
                    ui.set_max_width(500.0);
                    card_frame().show(ui, |ui| {
                        ui.vertical_centered(|ui| {
                            ui.label(RichText::new("BASELINE SCAN").size(12.0).strong().color(CYAN));
                            ui.add_space(12.0);
                            draw_radial_gauge(ui, 176.0, frac, CYAN, &format!("{:.0}%", frac * 100.0), &format!("{bg_frames} / {NUM_BACKGROUND_FRAMES} frames"), Some(pulse_t));
                            ui.add_space(12.0);
                            ui.label(RichText::new("Recording empty box").size(24.0).strong().color(TEXT_HI));
                            ui.label(RichText::new("Keep hands, tools, and the calibration disc completely clear.").size(15.0).color(TEXT_MID));
                            ui.add_space(12.0);
                            keycap_hints(ui, &[("Esc", "back to box")]);
                            if p.note.is_some() {
                                ui.add_space(8.0);
                                note_banner(ui, &p.note, ROSE);
                            }
                        });
                    });
                });
            } else if let Some((i, _)) = target {
                let round = if i < ROUND { 1 } else { 2 };
                let k = i % ROUND + 1;
                let accent = if round == 1 { CYAN } else { AMBER };
                if i == ROUND && !p.history.iter().any(|j| *j >= ROUND) {
                    note_banner(ui, &Some("Round 1 complete — now raise the disc 15–20 cm above the sand for Round 2.".into()), AMBER);
                    ui.add_space(10.0);
                }
                ui.columns(2, |cols| {
                    card_frame().show(&mut cols[0], |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("CALIBRATION MATRIX").size(11.0).strong().color(CYAN));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(RichText::new(format!("{done_count} / {}", 2 * ROUND)).size(13.0).monospace().color(EMERALD));
                            });
                        });
                        ui.add_space(6.0);
                        draw_point_matrix(ui, p, s.area, s.window, Some(i), pulse_t);
                        ui.add_space(8.0);
                        ui.horizontal_wrapped(|ui| {
                            pill(ui, "Locked", TARGET_GREEN);
                            pill(ui, "Not on target", TARGET_RED);
                            pill(ui, "Done", EMERALD);
                        });
                    });
                    card_frame().show(&mut cols[1], |ui| {
                        ui.horizontal(|ui| {
                            pill(ui, if round == 1 { "ROUND 1  ·  LOW" } else { "ROUND 2  ·  +15–20 CM" }, accent);
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(RichText::new(format!("Target {k} of {ROUND}")).size(15.0).strong().color(TEXT_HI));
                            });
                        });
                        ui.add_space(10.0);
                        let locked = target_locked(p);
                        let hold_frac = if locked { (p.held() / HOLD_SECONDS) as f32 } else { 0.0 };
                        let (g_col, g_top, g_sub) = if locked {
                            (TARGET_GREEN, format!("{:.1}s", p.held()), format!("locked · {HOLD_SECONDS:.0}s"))
                        } else if p.too_low {
                            (TARGET_RED, "LOW".into(), "raise disc".into())
                        } else if p.discs.len() > 1 {
                            (TARGET_RED, format!("{}", p.discs.len()), "discs seen".into())
                        } else if p.last.is_some() && p.discs.len() == 1 {
                            (TARGET_RED, "MOVE".into(), "next target".into())
                        } else {
                            (TARGET_RED, "—".into(), "align disc".into())
                        };
                        ui.vertical_centered(|ui| {
                            draw_radial_gauge(ui, 152.0, hold_frac, g_col, &g_top, &g_sub, (!locked).then_some(pulse_t));
                        });
                        ui.add_space(6.0);
                        let status_col = if locked { TARGET_GREEN } else { TARGET_RED };
                        ui.vertical_centered(|ui| {
                            ui.label(RichText::new(disc_status(p)).size(15.5).color(status_col));
                        });
                        if round == 2 {
                            ui.add_space(8.0);
                            draw_rise_meter(ui, p.live_rise());
                        }
                        ui.add_space(12.0);
                        ui.horizontal_wrapped(|ui| {
                            if ui.add(primary_button_small("Record now", 16.0)).clicked() {
                                action = Some(Setup::record);
                            }
                            if ui.add(ghost_button("Undo last")).clicked() {
                                action = Some(Setup::redo_last);
                            }
                            if ui.add(ghost_button("Restart")).clicked() {
                                action = Some(Setup::redo_all);
                            }
                        });
                        ui.add_space(8.0);
                        keycap_hints(ui, &[("Space", "record"), ("Backspace", "undo"), ("Esc", "box")]);
                        if p.note.is_some() {
                            ui.add_space(8.0);
                            note_banner(ui, &p.note, ROSE);
                        }
                    });
                });
                if space {
                    action = Some(Setup::record);
                }
            } else if let Some(cal) = &p.result {
                let rms = result_rms.unwrap_or(cal.rms);
                let vcol = verdict_color(rms);
                ui.columns(2, |cols| {
                    card_frame().show(&mut cols[0], |ui| {
                        ui.horizontal(|ui| {
                            draw_radial_gauge(ui, 128.0, (1.0 - (rms / 8.0) as f32).clamp(0.15, 1.0), vcol, &format!("{rms:.2}"), "px RMS", None);
                            ui.add_space(8.0);
                            ui.vertical(|ui| {
                                ui.label(RichText::new(match verdict(rms) {
                                    "good" => "EXCELLENT LOCK",
                                    "usable" => "USABLE ALIGNMENT",
                                    _ => "NEEDS REFINEMENT",
                                }).size(12.0).strong().color(vcol));
                                ui.label(RichText::new(match verdict(rms) {
                                    "good" => "Optical alignment is crisp.",
                                    "usable" => "Redo the amber points to tighten further.",
                                    _ => "Redo the highest-error points below.",
                                }).size(18.0).strong().color(TEXT_HI));
                                ui.label(RichText::new(format!("Good ≤ {GOOD_PX:.0} px  ·  Usable ≤ {USABLE_PX:.0} px")).size(13.0).color(TEXT_DIM));
                                ui.add_space(4.0);
                                let disc_msg = if p.discs.is_empty() { "Hold disc over sand to verify tracking" } else { "Disc tracked — check green cross on sand" };
                                pill(ui, disc_msg, if p.discs.is_empty() { TEXT_DIM } else { EMERALD });
                            });
                        });
                        if p.note.is_some() {
                            ui.add_space(8.0);
                            note_banner(ui, &p.note, ROSE);
                        }
                        ui.add_space(12.0);
                        if saved {
                            note_banner(ui, &Some("Calibration saved to ProjectorMatrix.dat and projector-window.txt.".into()), EMERALD);
                            ui.add_space(10.0);
                            if ui.add(primary_button("Close Set-Up")).clicked() {
                                v.quit = true;
                            }
                        } else {
                            ui.horizontal_wrapped(|ui| {
                                if ui.add(primary_button("Save Calibration")).clicked() {
                                    action = Some(Setup::save_projector);
                                }
                                if ui.add(ghost_button("Start points again")).clicked() {
                                    action = Some(Setup::redo_all);
                                }
                            });
                        }
                    });
                    card_frame().show(&mut cols[1], |ui| {
                        ui.label(RichText::new("ACCURACY HEATMAP (MAX PX ERROR)").size(11.0).strong().color(CYAN));
                        ui.add_space(6.0);
                        draw_error_heatmap(ui, cal, s.area, s.window);
                        ui.add_space(8.0);
                        ui.horizontal_wrapped(|ui| {
                            pill(ui, "Good ≤ 3 px", EMERALD);
                            pill(ui, "Usable ≤ 6 px", AMBER);
                            pill(ui, "Redo > 6 px", ROSE);
                        });
                    });
                });
                ui.add_space(12.0);
                card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(RichText::new("PER-POINT RESIDUALS  (ALL 24 TARGETS)").size(11.0).strong().color(CYAN));
                    ui.add_space(8.0);
                    ui.columns(2, |cols| {
                        for (col_idx, range) in [(0, 0..6), (1, 6..ROUND)] {
                            egui::Grid::new(format!("errors_dual_{col_idx}")).striped(true).spacing(Vec2::new(12.0, 6.0)).show(&mut cols[col_idx], |ui| {
                                for k in range {
                                    ui.label(RichText::new(format!("Pt {:>2}", k + 1)).monospace().strong().color(TEXT_MID));
                                    for (i, height) in [(k, "R1"), (k + ROUND, "R2")] {
                                        let e = cal.errors.get(i).copied().unwrap_or(f64::NAN);
                                        let ec = verdict_color(e);
                                        ui.label(RichText::new(format!("{height} {e:.1} px")).monospace().color(ec));
                                        pill(ui, verdict(e), ec);
                                        if ui.small_button(RichText::new("Redo").size(13.0)).clicked() {
                                            redo = Some(i);
                                        }
                                    }
                                    ui.end_row();
                                }
                            });
                        }
                    });
                });
            } else {
                card_frame().show(ui, |ui| {
                    note_banner(ui, &p.note, ROSE);
                    ui.add_space(8.0);
                    if ui.add(primary_button("Start the points again")).clicked() {
                        action = Some(Setup::redo_all);
                    }
                });
            }
        });
    });
    if fitting {
        handle_fit_area_keys(ui, s, v, slider_changed);
    } else if backspace {
        action = Some(Setup::redo_last);
    }
    if escape {
        action = Some(Setup::open_box);
    }
    if let Some(f) = action {
        f(s);
    }
    if let Some(i) = redo {
        s.redo_point(i);
    }
}

/// Single-screen / `--window` mode: pure black outside `SafeArea`, bounded precision optics + sleek compact glass HUD inside.
fn draw_projector_single(ui: &mut Ui, s: &mut Setup, v: &mut View) {
    let (window, ppp) = (s.window, ui.ctx().pixels_per_point());
    let full = ui.ctx().viewport_rect();
    let safe_rect = safe_rect_points(s.area, window, ppp, full);
    let [space, backspace, escape] = ui.input(|i| [Key::Space, Key::Backspace, Key::Escape].map(|k| i.key_pressed(k)));
    let target = s.target();
    let mut action: Option<fn(&mut Setup)> = None;
    let mut redo = None;
    let mut slider_changed = false;
    let fitting = matches!(&s.step, Step::Projector(p) if p.fitting_area);

    draw_projector_output(ui, s, if fitting { Some(v.selected_edge) } else { None });

    let pad = (14.0 / ppp).clamp(8.0, 18.0);
    let inner = safe_rect.shrink(pad);
    let inner = if inner.is_positive() { inner } else { safe_rect };
    let body_size = (inner.width() / 56.0).clamp(12.0, 17.0);
    let head_size = (body_size * 1.18).clamp(14.0, 21.0);

    let mut content_rect = inner;
    if !fitting {
        if let Some((_, cross)) = target {
            let c = to_points(cross, window, ppp);
            let half_h = (inner.height() * 0.42).max(90.0).min(inner.height());
            content_rect = if c.y < safe_rect.center().y {
                Rect::from_min_max(Pos2::new(inner.min.x, inner.max.y - half_h), inner.max)
            } else {
                Rect::from_min_max(inner.min, Pos2::new(inner.max.x, inner.min.y + half_h))
            };
        }
    } else {
        content_rect = inner.shrink((12.0 / ppp).clamp(6.0, 16.0));
        if !content_rect.is_positive() {
            content_rect = inner;
        }
    }

    ui.scope_builder(UiBuilder::new().max_rect(content_rect), |ui| {
        ui.set_clip_rect(safe_rect);
        ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
        ui.spacing_mut().button_padding = Vec2::new(10.0, 5.0);
        let head = |t: String| RichText::new(t).size(head_size).strong().color(TEXT_HI);
        let body = |t: String| RichText::new(t).size(body_size).color(TEXT_MID);

        egui::Frame::NONE
            .fill(Color32::from_rgba_unmultiplied(10, 16, 27, 224))
            .stroke(Stroke::new(1.0, c_alpha(CYAN, 85)))
            .corner_radius(egui::CornerRadius::same(12))
            .inner_margin(egui::Margin::same(12))
            .show(ui, |ui| {
                egui::ScrollArea::vertical().max_height(content_rect.height().max(40.0)).show(ui, |ui| {
                    if fitting {
                        ui.label(RichText::new("SAFE AREA  ·  FIT INSIDE SAND WALLS").size((body_size - 2.0).max(10.5)).strong().color(CYAN));
                        let (confirm, reset, sc) = draw_area_controls(ui, s, v, true, body_size);
                        slider_changed = sc;
                        if confirm {
                            action = Some(Setup::confirm_area);
                        } else if reset {
                            action = Some(Setup::reset_area);
                        }
                        if let Step::Projector(p) = &s.step {
                            note_banner(ui, &p.note, ROSE);
                        }
                        return;
                    }
                    let Step::Projector(p) = &s.step else { return };
                    if p.background_frames < NUM_BACKGROUND_FRAMES {
                        ui.label(head("Scanning empty box — keep hands & disc clear".into()));
                        ui.add(egui::ProgressBar::new(p.background_frames as f32 / NUM_BACKGROUND_FRAMES as f32).text(format!("{} / {NUM_BACKGROUND_FRAMES} frames", p.background_frames)));
                        ui.horizontal_wrapped(|ui| {
                            if ui.button(body("Adjust bounds".into())).clicked() {
                                action = Some(Setup::open_fit_area);
                            }
                            if ui.button(body("< Box".into())).clicked() {
                                action = Some(Setup::open_box);
                            }
                        });
                    } else if let Some((i, _)) = target {
                        let round = if i < ROUND { 1 } else { 2 };
                        let k = i % ROUND + 1;
                        let accent = if round == 1 { CYAN } else { AMBER };
                        ui.horizontal_wrapped(|ui| {
                            pill(ui, &format!("R{round}  ·  {k}/{ROUND}"), accent);
                            ui.label(head(if round == 1 { "Hold disc level with sand on reticle".into() } else { "Hold disc 15–20 cm higher on reticle".into() }));
                        });
                        let locked = target_locked(p);
                        ui.label(RichText::new(disc_status(p)).size(body_size).color(if locked { TARGET_GREEN } else { TARGET_RED }));
                        ui.horizontal_wrapped(|ui| {
                            keycap_hints(ui, &[("Space", "record"), ("Backspace", "undo"), ("Esc", "box")]);
                            if ui.small_button(body("Bounds".into())).clicked() {
                                action = Some(Setup::open_fit_area);
                            }
                        });
                        note_banner(ui, &p.note, ROSE);
                        if space {
                            action = Some(Setup::record);
                        }
                    } else if let Some(cal) = &p.result {
                        let vc = verdict_color(cal.rms);
                        ui.horizontal_wrapped(|ui| {
                            pill(ui, &format!("{:.1} px RMS", cal.rms), vc);
                            ui.label(head(match verdict(cal.rms) {
                                "good" => "Calibration locked.".into(),
                                "usable" => "Usable — redo amber points to tighten.".into(),
                                _ => "Redo the highest-error points.".into(),
                            }));
                        });
                        note_banner(ui, &p.note, ROSE);
                        if p.saved {
                            ui.horizontal_wrapped(|ui| {
                                pill(ui, "SAVED", EMERALD);
                                if ui.add(primary_button_small("Close Set-Up", head_size)).clicked() {
                                    v.quit = true;
                                }
                            });
                        } else {
                            ui.horizontal_wrapped(|ui| {
                                if ui.add(primary_button_small("Save Calibration", head_size)).clicked() {
                                    action = Some(Setup::save_projector);
                                }
                                if ui.button(body("Start again".into())).clicked() {
                                    action = Some(Setup::redo_all);
                                }
                                if ui.button(body("Bounds".into())).clicked() {
                                    action = Some(Setup::open_fit_area);
                                }
                            });
                        }
                        egui::Grid::new("errors_single").striped(true).spacing(Vec2::new(8.0, 4.0)).show(ui, |ui| {
                            for k in 0..ROUND {
                                ui.label(RichText::new(format!("Pt {}:", k + 1)).size(body_size).monospace().color(TEXT_DIM));
                                for (i, height) in [(k, "R1"), (k + ROUND, "R2")] {
                                    let e = cal.errors.get(i).copied().unwrap_or(f64::NAN);
                                    ui.label(RichText::new(format!("{height} {e:.1} px")).size(body_size).monospace().color(verdict_color(e)));
                                    if ui.small_button(body("Redo".into())).clicked() {
                                        redo = Some(i);
                                    }
                                }
                                ui.end_row();
                            }
                        });
                    } else {
                        note_banner(ui, &p.note, ROSE);
                        if ui.add(primary_button_small("Start again", head_size)).clicked() {
                            action = Some(Setup::redo_all);
                        }
                    }
                });
            });
    });

    if fitting {
        handle_fit_area_keys(ui, s, v, slider_changed);
    } else if backspace {
        action = Some(Setup::redo_last);
    }
    if escape {
        action = Some(Setup::open_box);
    }
    if let Some(f) = action {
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
    label: &'static str,
    last_metrics: Option<((u32, u32), u64, u32)>,
}

impl Win {
    fn log_metrics(&mut self) {
        let sz = self.window.inner_size();
        let sf = self.window.scale_factor();
        let ppp = self.egui.egui_ctx.pixels_per_point();
        let key = ((sz.width, sz.height), sf.to_bits(), ppp.to_bits());
        if self.last_metrics != Some(key) {
            let mon = self.window.current_monitor().and_then(|m| m.name()).unwrap_or_default();
            log::info(&format!(
                "set-up: {} window monitor={mon:?} inner_size={}x{} scale_factor={sf} pixels_per_point={ppp}",
                self.label, sz.width, sz.height
            ));
            self.last_metrics = Some(key);
        }
    }
}

struct App {
    opts: Options,
    setup: Setup,
    view: View,
    frames: mpsc::Receiver<RawFrame>,
    gl_config: Option<Config>,
    win: Option<Win>,
    projector_win: Option<Win>,
    projector_screen: Option<String>,
    projector_failed: bool,
    current_gl: Option<WindowId>,
    /// The screen the main window fills now, by name.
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
            // Its pictures grow with the window: the whole screen but the desktop's own bars.
            None => attrs.with_inner_size(winit::dpi::LogicalSize::new(1200.0, 850.0)).with_maximized(true),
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
        let id = window.id();
        self.gl_config = Some(config);
        self.current_gl = Some(id);
        let mut win = Win { egui, gl, surface, context, window, label: "control", last_metrics: None };
        win.log_metrics();
        Ok(win)
    }

    fn make_current(&mut self, id: WindowId) {
        if self.current_gl == Some(id) {
            return;
        }
        let target = self
            .win
            .as_ref()
            .filter(|w| w.window.id() == id)
            .or_else(|| self.projector_win.as_ref().filter(|w| w.window.id() == id));
        if let Some(w) = target {
            if let Err(e) = w.context.make_current(&w.surface) {
                log::warn(&format!("set-up: cannot make {} GL context current: {e}", w.label));
            } else {
                self.current_gl = Some(id);
            }
        }
    }

    fn create_projector_win(&mut self, el: &ActiveEventLoop, target: &str) -> Result<Win, String> {
        let config = self.gl_config.clone().ok_or("No GL config available.")?;
        let monitor = el
            .available_monitors()
            .enumerate()
            .find(|(i, m)| screen_name(m, *i) == target)
            .map(|(_, m)| m)
            .ok_or_else(|| format!("Monitor {target} is no longer connected."))?;
        let attrs = Window::default_attributes()
            .with_title("Sandbox: projector")
            .with_decorations(false)
            .with_fullscreen(Some(Fullscreen::Borderless(Some(monitor))));
        let window = glutin_winit::finalize_window(el, attrs, &config).map_err(|e| format!("Cannot open projector window: {e}"))?;
        let raw = window.window_handle().map_err(|e| e.to_string())?.as_raw();
        let ctx_attrs = ContextAttributesBuilder::new()
            .with_profile(GlProfile::Core)
            .with_context_api(ContextApi::OpenGl(Some(Version::new(3, 3))))
            .build(Some(raw));
        let display = config.display();
        let not_current = unsafe { display.create_context(&config, &ctx_attrs) }
            .map_err(|e| format!("Cannot create projector OpenGL context: {e}"))?;
        let surface_attrs = window.build_surface_attributes(Default::default()).map_err(|e| e.to_string())?;
        let surface = unsafe { display.create_window_surface(&config, &surface_attrs) }.map_err(|e| e.to_string())?;
        let context = not_current.make_current(&surface).map_err(|e| e.to_string())?;
        if let Err(e) = surface.set_swap_interval(&context, SwapInterval::Wait(NonZeroU32::MIN)) {
            log::warn(&format!("Cannot set projector swap interval: {e}"));
        }
        let gl = Arc::new(unsafe { glow::Context::from_loader_function_cstr(|s| display.get_proc_address(s)) });
        let egui = egui_glow::EguiGlow::new(el, gl.clone(), None, Some(window.scale_factor() as f32), false);
        egui.egui_ctx.set_theme(egui::Theme::Dark);
        let id = window.id();
        self.current_gl = Some(id);
        let mut win = Win { egui, gl, surface, context, window, label: "projector", last_metrics: None };
        win.log_metrics();
        Ok(win)
    }

    fn close_projector_win(&mut self) {
        if let Some(mut proj) = self.projector_win.take() {
            let _ = proj.context.make_current(&proj.surface);
            proj.egui.destroy();
            let _ = proj.context.make_not_current_in_place();
            if self.current_gl == Some(proj.window.id()) {
                self.current_gl = None;
            }
            log::info("set-up: closed projector window");
        }
        self.projector_screen = None;
        self.view.dual_projector = false;
    }

    fn dual_projector_target(&self) -> Option<String> {
        if self.opts.window.is_some() || self.view.show_here.is_some() || !matches!(self.setup.step, Step::Projector(_)) {
            return None;
        }
        if self.setup.screens.len() < 2 {
            return None;
        }
        let chosen = self.setup.chosen.as_deref()?;
        if !self.setup.screens.iter().any(|s| s.name == chosen) {
            return None;
        }
        let control_mon = self.win.as_ref().and_then(|w| w.window.current_monitor()).and_then(|m| m.name());
        if control_mon.as_deref() == Some(chosen) {
            return None;
        }
        Some(chosen.to_string())
    }

    fn sync_projector_win(&mut self, el: &ActiveEventLoop) {
        let want = self.dual_projector_target();
        if !matches!(self.setup.step, Step::Projector(_)) {
            self.projector_failed = false;
        }
        match want {
            Some(target) => {
                if self.projector_screen.as_deref() != Some(target.as_str()) {
                    self.close_projector_win();
                    if !self.projector_failed {
                        match self.create_projector_win(el, &target) {
                            Ok(w) => {
                                log::info(&format!("set-up: opened projector window fullscreen on {target}"));
                                self.projector_win = Some(w);
                                self.projector_screen = Some(target);
                            }
                            Err(e) => {
                                log::warn(&format!("set-up: falling back to single window ({e})"));
                                self.projector_failed = true;
                            }
                        }
                    }
                }
                self.view.dual_projector = self.projector_win.is_some();
            }
            None => self.close_projector_win(),
        }
    }

    fn refresh_projector_metrics(&mut self) {
        if let Some(proj) = self.projector_win.as_ref() {
            let size = proj.window.inner_size();
            if size.width > 0 && size.height > 0 {
                self.setup.window = (size.width, size.height);
            }
            self.setup.monitor = proj
                .window
                .current_monitor()
                .and_then(|m| m.name())
                .or_else(|| self.projector_screen.clone())
                .unwrap_or_default();
        } else if let Some(main) = self.win.as_ref() {
            let size = main.window.inner_size();
            self.setup.window = (size.width, size.height);
            self.setup.monitor = main.window.current_monitor().and_then(|m| m.name()).unwrap_or_default();
        }
    }

    fn redraw_main(&mut self, el: &ActiveEventLoop) {
        if self.win.is_none() {
            return;
        }
        while let Ok(f) = self.frames.try_recv() {
            self.setup.frame(f);
        }
        self.sync_projector_win(el);
        self.refresh_projector_metrics();
        if let Some(d) = self.driver.as_mut() {
            if !d(&mut self.setup) {
                el.exit();
                return;
            }
            self.sync_projector_win(el);
            self.refresh_projector_metrics();
        }
        let main_id = {
            let win = self.win.as_mut().unwrap();
            let (setup, view) = (&mut self.setup, &mut self.view);
            win.egui.run(&win.window, |ui| draw(ui, setup, view));
            win.log_metrics();
            win.window.id()
        };
        if self.view.quit {
            el.exit();
        }
        self.sync_projector_win(el);
        self.refresh_projector_metrics();
        let want_full = if self.projector_win.is_some() { None } else { self.view.fullscreen(&self.setup, self.opts.window.is_some()) };
        if want_full != self.applied {
            let found = want_full
                .as_ref()
                .and_then(|n| el.available_monitors().enumerate().find(|(i, m)| screen_name(m, *i) == *n));
            log::info(&format!("set-up: control window full screen on {want_full:?}"));
            if let Some(win) = self.win.as_mut() {
                win.window.set_fullscreen(want_full.as_ref().map(|_| Fullscreen::Borderless(found.map(|(_, m)| m))));
                win.log_metrics();
            }
            self.applied = want_full;
        }
        self.make_current(main_id);
        if let Some(win) = self.win.as_mut() {
            unsafe {
                win.gl.disable(glow::SCISSOR_TEST);
                win.gl.clear_color(0.0, 0.0, 0.0, 1.0);
                win.gl.clear(glow::COLOR_BUFFER_BIT);
            }
            win.egui.paint(&win.window);
            if let Err(e) = win.surface.swap_buffers(&win.context) {
                log::warn(&format!("Cannot show the frame: {e}"));
            }
        }
        if let Some(proj) = self.projector_win.as_ref() {
            proj.window.request_redraw();
        }
    }

    fn redraw_projector(&mut self) {
        let Some(proj_id) = self.projector_win.as_ref().map(|w| w.window.id()) else { return };
        self.refresh_projector_metrics();
        let fitting = matches!(&self.setup.step, Step::Projector(p) if p.fitting_area);
        let selected_edge = if fitting { Some(self.view.selected_edge) } else { None };
        let setup = &self.setup;
        if let Some(proj) = self.projector_win.as_mut() {
            proj.egui.run(&proj.window, |ui| draw_projector_output(ui, setup, selected_edge));
            proj.log_metrics();
        }
        self.make_current(proj_id);
        if let Some(proj) = self.projector_win.as_mut() {
            unsafe {
                proj.gl.disable(glow::SCISSOR_TEST);
                proj.gl.clear_color(0.0, 0.0, 0.0, 1.0);
                proj.gl.clear(glow::COLOR_BUFFER_BIT);
            }
            proj.egui.paint(&proj.window);
            if let Err(e) = proj.surface.swap_buffers(&proj.context) {
                log::warn(&format!("Cannot show the projector frame: {e}"));
            }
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

    fn window_event(&mut self, el: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if self.projector_win.as_ref().is_some_and(|w| w.window.id() == id) {
            let repaint = if let Some(proj) = self.projector_win.as_mut() {
                !matches!(event, WindowEvent::RedrawRequested) && proj.egui.on_window_event(&proj.window, &event).repaint
            } else {
                false
            };
            if matches!(event, WindowEvent::KeyboardInput { .. } | WindowEvent::ModifiersChanged(_)) {
                if let Some(main) = self.win.as_mut() {
                    let _ = main.egui.on_window_event(&main.window, &event);
                    main.window.request_redraw();
                }
            }
            match event {
                WindowEvent::CloseRequested => self.setup.open_box(),
                WindowEvent::Resized(size) => {
                    if let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) {
                        self.make_current(id);
                        if let Some(proj) = self.projector_win.as_mut() {
                            proj.surface.resize(&proj.context, w, h);
                            proj.log_metrics();
                        }
                    }
                    self.refresh_projector_metrics();
                    if let Some(proj) = self.projector_win.as_ref() {
                        proj.window.request_redraw();
                    }
                }
                WindowEvent::ScaleFactorChanged { .. } => {
                    if let Some(proj) = self.projector_win.as_mut() {
                        proj.log_metrics();
                        proj.window.request_redraw();
                    }
                }
                WindowEvent::Focused(_) => {
                    if let Some(proj) = self.projector_win.as_ref() {
                        proj.window.request_redraw();
                    }
                }
                WindowEvent::RedrawRequested => self.redraw_projector(),
                _ if repaint => {
                    if let Some(proj) = self.projector_win.as_ref() {
                        proj.window.request_redraw();
                    }
                }
                _ => {}
            }
            return;
        }
        let Some(win) = self.win.as_mut().filter(|w| w.window.id() == id) else { return };
        let repaint = !matches!(event, WindowEvent::RedrawRequested) && win.egui.on_window_event(&win.window, &event).repaint;
        match event {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::Resized(size) => {
                if let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) {
                    self.make_current(id);
                    if let Some(win) = self.win.as_mut() {
                        win.surface.resize(&win.context, w, h);
                        win.log_metrics();
                    }
                }
                if let Some(win) = self.win.as_ref() {
                    win.window.request_redraw();
                }
            }
            WindowEvent::ScaleFactorChanged { .. } => {
                if let Some(win) = self.win.as_mut() {
                    win.log_metrics();
                    win.window.request_redraw();
                }
            }
            WindowEvent::Focused(_) => win.window.request_redraw(),
            WindowEvent::RedrawRequested => self.redraw_main(el),
            _ if repaint => win.window.request_redraw(),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _el: &ActiveEventLoop) {
        let live = self.driver.is_some()
            || self.view.show_here.is_some()
            || matches!(self.setup.step, Step::Box(BoxStep::Capturing(_)) | Step::Projector(_));
        if live {
            if let Some(w) = &self.win {
                w.window.request_redraw();
            }
            if let Some(p) = &self.projector_win {
                p.window.request_redraw();
            }
        }
    }

    fn exiting(&mut self, _el: &ActiveEventLoop) {
        self.close_projector_win();
        if let Some(mut w) = self.win.take() {
            let _ = w.context.make_current(&w.surface);
            w.egui.destroy();
            let _ = w.context.make_not_current_in_place();
            self.current_gl = None;
        }
    }
}

/// Runs the set-up window until it is closed.
pub fn run(opts: Options) -> Result<(), String> {
    run_with(opts, None)
}

/// `run`, with `driver` acting before each frame (tests).
pub fn run_with(opts: Options, driver: Option<Driver>) -> Result<(), String> {
    let dir = opts.settings_dir.clone().unwrap_or_else(crate::platform::settings_dir);
    // The sandbox's own settings: the same camera, files and screen as the sandbox uses.
    let (settings, _) = crate::settings::load(&dir.join("sandbox.toml"));
    let spec = opts.source.clone().unwrap_or_else(|| settings.source.clone());
    // The camera's own smoothing off, as the set-up needs.
    let mut source = crate::depth::open(&spec, false)?;
    let mut setup = Setup::new(dir, &settings, source.as_ref());
    if let Some(d) = &opts.display {
        setup.chosen = Some(d.clone());
    }
    log::info(&format!("set-up: depth source {}, settings in {}", source.describe(), setup.settings_dir.display()));
    // Bounded: while the window is hidden nothing is drawn or taken, and the camera's frames are dropped.
    let (tx, rx) = mpsc::sync_channel(4);
    source.start(Box::new(move |f| {
        let _ = tx.try_send(f);
    }));
    let mut builder = EventLoop::builder();
    // A test drives the window from its own thread; the same flag serves X11 and Wayland.
    #[cfg(target_os = "linux")]
    winit::platform::x11::EventLoopBuilderExtX11::with_any_thread(&mut builder, true);
    #[cfg(windows)]
    winit::platform::windows::EventLoopBuilderExtWindows::with_any_thread(&mut builder, true);
    let ran = builder.build().map_err(|e| format!("Cannot open a window on this display: {e}")).and_then(|el| {
        let mut app = App {
            opts,
            setup,
            view: View::default(),
            frames: rx,
            gl_config: None,
            win: None,
            projector_win: None,
            projector_screen: None,
            projector_failed: false,
            current_gl: None,
            applied: None,
            driver,
            error: None,
        };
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
            projection: crate::geom::IDENTITY,
            depth: vec![0.0; 4],
        };
        let img = shade(&cap, Some(&[0.0, 0.0, f32::NAN, 0.0]));
        assert_eq!(img.pixels()[0], Color32::from_gray(110));
        assert_eq!(img.pixels()[2], Color32::from_rgb(232, 208, 150));
        assert!(shade(&cap, None).pixels().iter().all(|p| *p == Color32::from_gray(110)));
    }

    #[test]
    fn projector_step_transitions_and_persists_area() {
        use crate::depth::synth::{scene_from_name, SceneGenerator, SyntheticSource};
        let dir = std::env::temp_dir().join(format!("tc-ui-transitions-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let src = SyntheticSource::new("flat").unwrap();
        let mut s = Setup::new(dir.clone(), &Settings::default(), &src);
        let mut gen = SceneGenerator::new(scene_from_name("flat").unwrap());
        let mut next_frame = |t: f64| RawFrame { width: 512, height: 424, time: t, data: gen.next_frame() };

        // Save a box first so Step 3 can open.
        s.open_box();
        s.take_picture();
        for k in 0..BOX_FRAMES {
            s.frame(next_frame(k as f64 / 30.0));
        }
        s.save_box();

        // Enter Step 3: starts in FitArea and ignores background frames until confirmed.
        s.window = (1280, 800);
        s.monitor = "HDMI-1".into();
        s.open_projector();
        let phase = |s: &Setup| match &s.step {
            Step::Projector(p) => p.phase(),
            _ => panic!("expected projector step"),
        };
        assert_eq!(phase(&s), ProjectorPhase::FitArea);
        for k in 0..10 {
            s.frame(next_frame(k as f64 / 30.0));
        }
        let Step::Projector(p) = &s.step else { panic!() };
        assert_eq!(p.background_frames, 0);
        assert!(s.target().is_none());

        // Adjust & confirm SafeArea -> persists projector-area.txt and moves to Background.
        let custom = SafeArea { left: 209.0 / 1280.0, top: 94.0 / 800.0, right: 1165.0 / 1280.0, bottom: 747.0 / 800.0 };
        s.set_area(custom);
        s.confirm_area();
        assert_eq!(phase(&s), ProjectorPhase::Background);
        let loaded = projector::read_area(&dir.join(AREA_FILE)).unwrap();
        assert_eq!(loaded.to_pixels((1280, 800)), (209.0, 94.0, 1165.0, 747.0));

        // Reset restores default inset and saves atomically.
        s.reset_area();
        assert_eq!(s.area, SafeArea::default());
        assert_eq!(projector::read_area(&dir.join(AREA_FILE)).unwrap(), SafeArea::default());

        // After NUM_BACKGROUND_FRAMES, phase moves to Collect with target inside SafeArea.
        for k in 0..NUM_BACKGROUND_FRAMES {
            s.frame(next_frame(k as f64 / 30.0));
        }
        assert_eq!(phase(&s), ProjectorPhase::Collect);
        let (i, cross) = s.target().unwrap();
        assert_eq!(i, 0);
        assert_eq!(cross, projector::crosshair_in(0, GRID, (1280, 800), s.area));
        let (x0, y0, x1, y1) = s.area.to_pixels((1280, 800));
        let y_top = 800.0 - cross[1];
        assert!(cross[0] > x0 && cross[0] < x1 && y_top > y0 && y_top < y1);

        // Dual-screen and single-screen projector pages draw cleanly at both phases without panicking.
        let ctx = egui::Context::default();
        style(&ctx);
        let mut view = View { dual_projector: true, ..Default::default() };
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0));
        let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
        ctx.run_ui(input.clone(), |ui| draw(ui, &mut s, &mut view)).drop_without_applying_deltas();
        ctx.run_ui(input.clone(), |ui| draw_projector_output(ui, &s, None)).drop_without_applying_deltas();
        view.dual_projector = false;
        ctx.run_ui(input.clone(), |ui| draw(ui, &mut s, &mut view)).drop_without_applying_deltas();

        // Reloading Setup picks up projector-area.txt automatically.
        s.set_area(custom);
        s.save_area();
        let reloaded = Setup::new(dir.clone(), &Settings::default(), &src);
        assert_eq!(reloaded.area.to_pixels((1280, 800)), (209.0, 94.0, 1165.0, 747.0));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn safe_rect_clamps_to_viewport() {
        let vp = Rect::from_min_size(Pos2::ZERO, Vec2::new(1024.0, 768.0));
        let r = safe_rect_points(SafeArea::default(), (1024, 768), 1.0, vp);
        assert_eq!(r, Rect::from_min_max(Pos2::new(102.0, 77.0), Pos2::new(922.0, 691.0)));
        assert!(vp.contains_rect(r));
        let r_hidpi = safe_rect_points(SafeArea::default(), (1280, 800), 1.25, vp);
        assert!(vp.contains_rect(r_hidpi));
    }
}
