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
const RING: Color32 = Color32::from_rgb(255, 215, 0);
const RED: Color32 = Color32::from_rgb(0xb0, 0, 0);
const BIG: f32 = 30.0;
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

/// Large text for a person reading at arm's length or at the projector.
pub fn style(ctx: &egui::Context) {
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
        egui::ScrollArea::vertical().show(ui, |ui| {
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
    let projector_saved = s.matrix_file.exists();
    let default_dir = crate::platform::settings_dir() == s.settings_dir;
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
    let outline: Vec<Pos2> = boxfit::ring(p.dots, |d| *d).into_iter().map(screen).collect();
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

fn draw_bounded_crosshair(painter: &egui::Painter, safe_rect: Rect, center: Pos2, ppp: f32) {
    let clipped = painter.with_clip_rect(safe_rect);
    let stroke = Stroke::new((3.0 / ppp).max(1.0), Color32::WHITE);
    let inner = safe_rect.shrink(stroke.width * 0.5);
    if !inner.is_positive() {
        return;
    }
    let (arm, gap, ring) = (CROSS_ARM_PX / ppp, CROSS_GAP_PX / ppp, CROSS_RING_PX / ppp);
    draw_bounded_arm(&clipped, inner, Pos2::new(center.x - arm, center.y), Pos2::new(center.x - gap, center.y), stroke);
    draw_bounded_arm(&clipped, inner, Pos2::new(center.x + gap, center.y), Pos2::new(center.x + arm, center.y), stroke);
    draw_bounded_arm(&clipped, inner, Pos2::new(center.x, center.y - arm), Pos2::new(center.x, center.y - gap), stroke);
    draw_bounded_arm(&clipped, inner, Pos2::new(center.x, center.y + gap), Pos2::new(center.x, center.y + arm), stroke);
    clipped.circle_stroke(center, ring, Stroke::new((2.0 / ppp).max(1.0), Color32::WHITE));
}

fn draw_disc_checks(painter: &egui::Painter, safe_rect: Rect, cal: &Calibration, discs: &[Disk], window: (u32, u32), ppp: f32) {
    let clipped = painter.with_clip_rect(safe_rect);
    let stroke = Stroke::new((3.0 / ppp).max(1.0), Color32::WHITE);
    let inner = safe_rect.shrink(stroke.width * 0.5);
    if !inner.is_positive() {
        return;
    }
    let arm = DISC_CROSS_PX / ppp;
    let font = egui::FontId::proportional((20.0 / ppp).clamp(12.0, 22.0));
    for d in discs {
        let q = to_points(projector::project(&cal.matrix, window, d.center), window, ppp);
        if !safe_rect.expand(arm).contains(q) {
            continue;
        }
        draw_bounded_arm(&clipped, inner, Pos2::new(q.x - arm, q.y), Pos2::new(q.x + arm, q.y), stroke);
        draw_bounded_arm(&clipped, inner, Pos2::new(q.x, q.y - arm), Pos2::new(q.x, q.y + arm), stroke);
        let galley = clipped.layout_no_wrap("disc".into(), font.clone(), Color32::WHITE);
        let sz = galley.size();
        if sz.x <= inner.width() && sz.y <= inner.height() {
            let pad = 8.0 / ppp;
            let mut x = q.x + pad;
            if x + sz.x > inner.max.x {
                x = q.x - pad - sz.x;
            }
            let mut y = q.y + pad;
            if y + sz.y > inner.max.y {
                y = q.y - pad - sz.y;
            }
            let pos = Pos2::new(x.clamp(inner.min.x, inner.max.x - sz.x), y.clamp(inner.min.y, inner.max.y - sz.y));
            clipped.galley(pos, galley, Color32::WHITE);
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
    let border_w = (3.0 / ppp).max(1.5);
    clipped.rect_stroke(safe_rect, 0.0, Stroke::new(border_w, Color32::WHITE), StrokeKind::Inside);
    if let Some(edge) = selected_edge {
        let hi = Stroke::new((5.0 / ppp).max(2.5), RING);
        let half = hi.width * 0.5;
        let inner = safe_rect.shrink(half);
        if inner.is_positive() {
            let seg = match edge {
                0 => [Pos2::new(inner.min.x, safe_rect.min.y), Pos2::new(inner.min.x, safe_rect.max.y)],
                1 => [Pos2::new(safe_rect.min.x, inner.min.y), Pos2::new(safe_rect.max.x, inner.min.y)],
                2 => [Pos2::new(inner.max.x, safe_rect.min.y), Pos2::new(inner.max.x, safe_rect.max.y)],
                _ => [Pos2::new(safe_rect.min.x, inner.max.y), Pos2::new(safe_rect.max.x, inner.max.y)],
            };
            clipped.line_segment(seg, hi);
        }
    }
    let tick = (28.0 / ppp).min(safe_rect.width() * 0.2).min(safe_rect.height() * 0.2);
    let tick_stroke = Stroke::new((4.0 / ppp).max(2.0), Color32::WHITE);
    let inner = safe_rect.shrink(tick_stroke.width * 0.5);
    if inner.is_positive() && tick > 2.0 {
        for (c, dx, dy) in [
            (inner.left_top(), tick, tick),
            (inner.right_top(), -tick, tick),
            (inner.left_bottom(), tick, -tick),
            (inner.right_bottom(), -tick, -tick),
        ] {
            clipped.line_segment([c, Pos2::new(c.x + dx, c.y)], tick_stroke);
            clipped.line_segment([c, Pos2::new(c.x, c.y + dy)], tick_stroke);
        }
    }
    if show_labels && safe_rect.width() > 140.0 / ppp && safe_rect.height() > 90.0 / ppp {
        let font = egui::FontId::proportional((16.0 / ppp).clamp(11.0, 18.0));
        let dim = Color32::from_gray(200);
        let pad = 10.0 / ppp;
        clipped.text(Pos2::new(safe_rect.min.x + pad, safe_rect.center().y), egui::Align2::LEFT_CENTER, "L", font.clone(), dim);
        clipped.text(Pos2::new(safe_rect.max.x - pad, safe_rect.center().y), egui::Align2::RIGHT_CENTER, "R", font.clone(), dim);
        clipped.text(Pos2::new(safe_rect.center().x, safe_rect.min.y + pad), egui::Align2::CENTER_TOP, "T", font.clone(), dim);
        clipped.text(Pos2::new(safe_rect.center().x, safe_rect.max.y - pad), egui::Align2::CENTER_BOTTOM, "B", font.clone(), dim);
        let (x0, y0, x1, y1) = area_px;
        let label = format!("Safe area: {:.0} x {:.0} px", (x1 - x0).max(0.0), (y1 - y0).max(0.0));
        clipped.text(safe_rect.center(), egui::Align2::CENTER_CENTER, label, font, Color32::from_gray(180));
    }
}

/// Draws the projector-only output: pure black everywhere outside `SafeArea`, bounded graphics strictly inside.
pub fn draw_projector_output(ui: &mut Ui, s: &Setup, selected_edge: Option<usize>) {
    let (window, ppp) = (s.window, ui.ctx().pixels_per_point());
    let full = ui.ctx().viewport_rect();
    let target = s.target();
    let Step::Projector(p) = &s.step else { return };
    egui::CentralPanel::default().frame(egui::Frame::NONE.fill(Color32::BLACK)).show(ui, |ui| {
        let painter = ui.painter();
        painter.rect_filled(full, 0.0, Color32::BLACK);
        let safe_rect = safe_rect_points(s.area, window, ppp, full);
        if p.fitting_area {
            draw_safe_border(painter, safe_rect, ppp, selected_edge, s.area.to_pixels(window), true);
        } else if p.background_frames < NUM_BACKGROUND_FRAMES {
            painter
                .with_clip_rect(safe_rect)
                .rect_stroke(safe_rect, 0.0, Stroke::new((1.5 / ppp).max(1.0), Color32::from_gray(70)), StrokeKind::Inside);
        } else if let Some((_, cross)) = target {
            let c = to_points(cross, window, ppp);
            draw_bounded_crosshair(painter, safe_rect, c, ppp);
        } else if let Some(cal) = &p.result {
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
        format!("x: {x0:.0}..{x1:.0} ({:.0} px)   y: {y0:.0}..{y1:.0} ({:.0} px)   of {} x {} px", x1 - x0, y1 - y0, window.0, window.1)
    } else {
        format!(
            "Left {:.1}%  Top {:.1}%  Right {:.1}%  Bottom {:.1}%",
            s.area.left * 100.0,
            s.area.top * 100.0,
            s.area.right * 100.0,
            s.area.bottom * 100.0
        )
    };
    ui.label(RichText::new(bounds).size(body_size));

    let slider_w = if compact { (ui.available_width() * 0.42).clamp(90.0, 220.0) } else { 320.0 };
    ui.spacing_mut().slider_width = slider_w;
    let mut area = s.area;
    let rows: [(usize, &str, f64, f64, f64, f64); 4] = [
        (0, "Left", area.left, 0.0, (area.right - projector::MIN_SAFE_SPAN).max(0.0), x0),
        (1, "Top", area.top, 0.0, (area.bottom - projector::MIN_SAFE_SPAN).max(0.0), y0),
        (2, "Right", area.right, (area.left + projector::MIN_SAFE_SPAN).min(1.0), 1.0, x1),
        (3, "Bottom", area.bottom, (area.top + projector::MIN_SAFE_SPAN).min(1.0), 1.0, y1),
    ];
    egui::Grid::new("safe_area_edges").spacing(Vec2::new(if compact { 6.0 } else { 10.0 }, if compact { 4.0 } else { 8.0 })).show(
        ui,
        |ui| {
            for (idx, name, val, min, max, px) in rows {
                let selected = v.selected_edge == idx;
                if ui.selectable_label(selected, RichText::new(name).size(body_size).strong()).clicked() {
                    v.selected_edge = idx;
                }
                let mut cur = val;
                let resp = ui.add(egui::Slider::new(&mut cur, min..=max).step_by(0.001).show_value(false));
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
                    format!("{px:.0} px ({:.1}%)", cur * 100.0)
                } else {
                    format!("{:.1}%", cur * 100.0)
                };
                ui.label(RichText::new(readout).size(body_size));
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
    ui.horizontal_wrapped(|ui| {
        let confirm_btn = if compact {
            egui::Button::new(RichText::new("Looks good, start calibration").size(body_size + 2.0).strong())
        } else {
            big_button("Looks good, start calibration")
        };
        if ui.add(confirm_btn).clicked() {
            confirm = true;
        }
        if ui.button(RichText::new("Reset").size(body_size)).clicked() {
            reset = true;
        }
    });
    ui.label(RichText::new("Tab: select edge. Arrow keys: move edge (Shift for larger steps). Esc: back to the box.").size((body_size - 2.0).max(11.0)));
    (confirm, reset, slider_changed)
}

fn disc_status(p: &ProjectorStep) -> String {
    let across = 2.0 * DISK_RADIUS;
    match p.discs.len() {
        _ if p.too_low => "The disc is at the first height. Hold it about 15-20 cm higher.".into(),
        0 => format!("No disc is found. Use a flat round disc {across:.0} cm across, and hold it level."),
        1 if p.last.is_some() => "The point is recorded. Move the disc to the new cross.".into(),
        1 if p.held() > 0.0 => format!("The disc is found. Hold it still: {:.1} of {HOLD_SECONDS:.0} seconds.", p.held()),
        1 => "The disc is found. Hold it still.".into(),
        n => format!("{n} discs are found. Keep only one disc over the sand."),
    }
}

fn draw_area_preview(ui: &mut Ui, area: SafeArea, window: (u32, u32)) {
    let aspect = if window.0 > 0 && window.1 > 0 { (window.0 as f32 / window.1 as f32).clamp(1.0, 2.2) } else { 1.6 };
    let size = Vec2::new(220.0, 220.0 / aspect);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 2.0, Color32::BLACK);
    painter.rect_stroke(rect, 2.0, Stroke::new(1.5, Color32::from_gray(130)), StrokeKind::Inside);
    let a = area.clamped();
    let inner = Rect::from_min_max(
        Pos2::new(rect.min.x + rect.width() * a.left as f32, rect.min.y + rect.height() * a.top as f32),
        Pos2::new(rect.min.x + rect.width() * a.right as f32, rect.min.y + rect.height() * a.bottom as f32),
    );
    painter.rect_filled(inner, 0.0, Color32::from_gray(45));
    painter.rect_stroke(inner, 0.0, Stroke::new(2.0, Color32::WHITE), StrokeKind::Inside);
}

fn projector_page(ui: &mut Ui, s: &mut Setup, v: &mut View) {
    if v.dual_projector {
        draw_projector_controls(ui, s, v);
    } else {
        draw_projector_single(ui, s, v);
    }
}

/// Dual-screen mode: all controls, status, progress, and RMS errors live on the control screen.
fn draw_projector_controls(ui: &mut Ui, s: &mut Setup, v: &mut View) {
    let [space, backspace, escape] = ui.input(|i| [Key::Space, Key::Backspace, Key::Escape].map(|k| i.key_pressed(k)));
    let target = s.target();
    let mut action: Option<fn(&mut Setup)> = None;
    let mut redo = None;
    let (fitting, bg_frames, saved, note_text, result_rms) = match &s.step {
        Step::Projector(p) => (p.fitting_area, p.background_frames, p.saved, p.note.clone(), p.result.as_ref().map(|c| c.rms)),
        _ => return,
    };
    let screen_desc = match (s.monitor.is_empty(), s.window) {
        (false, (w, h)) if w > 0 && h > 0 => format!("showing on {} ({w} x {h} px)", s.monitor),
        (false, _) => format!("showing on {}", s.monitor),
        (true, _) => "projector window".into(),
    };
    egui::Panel::top("projector_header").show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.heading(format!("3. The projector — {screen_desc}"));
            if ui.button("Back to the box").clicked() {
                action = Some(Setup::open_box);
            }
            if !fitting && ui.button("Adjust safe area").clicked() {
                action = Some(Setup::open_fit_area);
            }
        });
    });
    let mut slider_changed = false;
    egui::CentralPanel::default().show(ui, |ui| {
        egui::ScrollArea::vertical().show(ui, |ui| {
            if fitting {
                ui.heading("Fit the border inside the sand box");
                ui.label("Move all four edges until the white border on the sand sits strictly inside the wooden walls. Everything outside stays pure black.");
                let (confirm, reset, sc) = draw_area_controls(ui, s, v, false, 22.0);
                slider_changed = sc;
                if confirm {
                    action = Some(Setup::confirm_area);
                } else if reset {
                    action = Some(Setup::reset_area);
                }
                ui.add_space(8.0);
                draw_area_preview(ui, s.area, s.window);
                note(ui, &note_text);
                return;
            }
            let Step::Projector(p) = &s.step else { return };
            if bg_frames < NUM_BACKGROUND_FRAMES {
                ui.heading("Recording the empty box. Keep your hands and the disc out of it.");
                ui.add(egui::ProgressBar::new(bg_frames as f32 / NUM_BACKGROUND_FRAMES as f32).text(format!("{bg_frames} of {NUM_BACKGROUND_FRAMES} frames")));
                ui.label("Esc: back to the box.");
                note(ui, &p.note);
            } else if let Some((i, _)) = target {
                if i == ROUND && !p.history.iter().any(|j| *j >= ROUND) {
                    ui.label(RichText::new("The first height is done. Now hold the disc higher for the second round.").strong().color(Color32::from_rgb(0x80, 0x50, 0)));
                }
                let k = i % ROUND + 1;
                ui.heading(if i < ROUND {
                    format!("First height, point {k} of {ROUND}: hold the disc level with the sand, centred on the cross.")
                } else {
                    format!("Second height, point {k} of {ROUND}: hold the disc about 15-20 cm above the sand, centred on the cross.")
                });
                let status = disc_status(p);
                let col = if p.too_low || p.discs.len() > 1 { RED } else { Color32::BLACK };
                ui.label(RichText::new(status).size(26.0).color(col));
                if p.discs.len() == 1 && p.last.is_none() && !p.too_low {
                    ui.add(egui::ProgressBar::new((p.held() / HOLD_SECONDS).clamp(0.0, 1.0) as f32).text(format!("Hold: {:.1} / {HOLD_SECONDS:.0} s", p.held())));
                }
                ui.label(format!("Discs seen: {}. Progress: {} of {} points recorded.", p.discs.len(), p.points.iter().flatten().count(), 2 * ROUND));
                ui.horizontal_wrapped(|ui| {
                    if ui.add(big_button("Record now")).clicked() {
                        action = Some(Setup::record);
                    }
                    if ui.button("Redo last point").clicked() {
                        action = Some(Setup::redo_last);
                    }
                    if ui.button("Start the points again").clicked() {
                        action = Some(Setup::redo_all);
                    }
                });
                ui.label("Space: record the point now. Backspace: redo the last point. Esc: back to the box.");
                note(ui, &p.note);
                if space {
                    action = Some(Setup::record);
                }
            } else if let Some(cal) = &p.result {
                ui.heading(match verdict(cal.rms) {
                    "good" => "The calibration is good.",
                    "usable" => "The calibration is usable. Redoing the points with the largest error can make it better.",
                    _ => "The calibration is not good enough. Redo the points with the largest error.",
                });
                ui.label(format!("Average error: {:.1} pixels. Good is up to {GOOD_PX:.0}, usable up to {USABLE_PX:.0}.", result_rms.unwrap_or(cal.rms)));
                ui.label(format!("Hold the disc over the sand: a cross marked \"disc\" should sit on its centre. Discs seen: {}.", p.discs.len()));
                note(ui, &p.note);
                if saved {
                    ui.heading("Saved. The sandbox will place its picture with this calibration from now on.");
                    if ui.add(big_button("Close the set-up")).clicked() {
                        v.quit = true;
                    }
                } else {
                    ui.horizontal(|ui| {
                        if ui.add(big_button("Save")).clicked() {
                            action = Some(Setup::save_projector);
                        }
                        if ui.button("Start the points again").clicked() {
                            action = Some(Setup::redo_all);
                        }
                    });
                }
                ui.separator();
                egui::Grid::new("errors_dual").show(ui, |ui| {
                    for k in 0..ROUND {
                        ui.label(format!("Point {}:", k + 1));
                        for (i, height) in [(k, "first height"), (k + ROUND, "second height")] {
                            let e = cal.errors.get(i).copied().unwrap_or(f64::NAN);
                            ui.label(format!("{height} {e:.1} px, {}.", verdict(e)));
                            if ui.button("Redo").clicked() {
                                redo = Some(i);
                            }
                        }
                        ui.end_row();
                    }
                });
            } else {
                note(ui, &p.note);
                if ui.add(big_button("Start the points again")).clicked() {
                    action = Some(Setup::redo_all);
                }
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

/// Single-screen / `--window` mode: pure black outside `SafeArea`, bounded graphics + compact controls inside.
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
    let body_size = (inner.width() / 54.0).clamp(12.0, 19.0);
    let head_size = (body_size * 1.2).clamp(14.0, 23.0);

    let mut content_rect = inner;
    if !fitting {
        if let Some((_, cross)) = target {
            let c = to_points(cross, window, ppp);
            let half_h = (inner.height() * 0.44).max(90.0).min(inner.height());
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
        ui.style_mut().visuals = egui::Visuals::dark();
        ui.visuals_mut().override_text_color = Some(Color32::WHITE);
        ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
        ui.spacing_mut().button_padding = Vec2::new(8.0, 4.0);
        let head = |t: String| RichText::new(t).size(head_size).strong();
        let body = |t: String| RichText::new(t).size(body_size);

        egui::Frame::NONE.fill(Color32::from_rgba_unmultiplied(0, 0, 0, 210)).inner_margin(6.0).show(ui, |ui| {
            egui::ScrollArea::vertical().max_height(content_rect.height().max(40.0)).show(ui, |ui| {
                if fitting {
                    ui.label(head("Fit the border inside the sand box".into()));
                    let (confirm, reset, sc) = draw_area_controls(ui, s, v, true, body_size);
                    slider_changed = sc;
                    if confirm {
                        action = Some(Setup::confirm_area);
                    } else if reset {
                        action = Some(Setup::reset_area);
                    }
                    if let Step::Projector(p) = &s.step {
                        note(ui, &p.note);
                    }
                    return;
                }
                let Step::Projector(p) = &s.step else { return };
                if p.background_frames < NUM_BACKGROUND_FRAMES {
                    ui.label(head("Recording the empty box. Keep hands and disc out.".into()));
                    ui.label(body(format!("{} of {NUM_BACKGROUND_FRAMES} frames.", p.background_frames)));
                    ui.horizontal_wrapped(|ui| {
                        if ui.button(body("Adjust safe area".into())).clicked() {
                            action = Some(Setup::open_fit_area);
                        }
                        if ui.button(body("Back to the box".into())).clicked() {
                            action = Some(Setup::open_box);
                        }
                    });
                } else if let Some((i, _)) = target {
                    if i == ROUND && !p.history.iter().any(|j| *j >= ROUND) {
                        ui.label(head("First height done. Now hold the disc higher for round 2.".into()));
                    }
                    let k = i % ROUND + 1;
                    ui.label(head(if i < ROUND {
                        format!("First height, point {k} of {ROUND}: disc level with sand on the cross.")
                    } else {
                        format!("Second height, point {k} of {ROUND}: disc 15-20 cm above sand on the cross.")
                    }));
                    ui.label(body(disc_status(p)));
                    ui.horizontal_wrapped(|ui| {
                        ui.label(body("Space: record · Backspace: redo last · Esc: box".into()));
                        if ui.small_button(body("Adjust safe area".into())).clicked() {
                            action = Some(Setup::open_fit_area);
                        }
                    });
                    note(ui, &p.note);
                    if space {
                        action = Some(Setup::record);
                    }
                } else if let Some(cal) = &p.result {
                    ui.label(head(match verdict(cal.rms) {
                        "good" => "The calibration is good.".into(),
                        "usable" => "Usable. Redoing the worst points can improve it.".into(),
                        _ => "Not good enough. Redo the points with the largest error.".into(),
                    }));
                    ui.label(body(format!(
                        "Average error: {:.1} px (good ≤ {GOOD_PX:.0}, usable ≤ {USABLE_PX:.0}). Hold disc to check \"disc\" cross.",
                        cal.rms
                    )));
                    note(ui, &p.note);
                    if p.saved {
                        ui.label(head("Saved.".into()));
                        if ui.button(head("Close the set-up".into())).clicked() {
                            v.quit = true;
                        }
                    } else {
                        ui.horizontal_wrapped(|ui| {
                            if ui.button(head("Save".into())).clicked() {
                                action = Some(Setup::save_projector);
                            }
                            if ui.button(body("Start again".into())).clicked() {
                                action = Some(Setup::redo_all);
                            }
                            if ui.button(body("Adjust safe area".into())).clicked() {
                                action = Some(Setup::open_fit_area);
                            }
                        });
                    }
                    egui::Grid::new("errors_single").spacing(Vec2::new(8.0, 4.0)).show(ui, |ui| {
                        for k in 0..ROUND {
                            ui.label(body(format!("Pt {}:", k + 1)));
                            for (i, height) in [(k, "1st"), (k + ROUND, "2nd")] {
                                let e = cal.errors.get(i).copied().unwrap_or(f64::NAN);
                                ui.label(body(format!("{height} {e:.1} px ({})", verdict(e))));
                                if ui.small_button(body("Redo".into())).clicked() {
                                    redo = Some(i);
                                }
                            }
                            ui.end_row();
                        }
                    });
                } else {
                    note(ui, &p.note);
                    if ui.button(head("Start the points again".into())).clicked() {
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
