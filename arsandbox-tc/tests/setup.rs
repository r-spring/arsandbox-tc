// AR Sandbox TC: the set-up screens clicked through without a camera (part 5, set-up, "Done when" 4).
// Copyright (C) 2026 the AR Sandbox TC authors.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use arsandbox_tc::boxlayout::BoxLayout;
use arsandbox_tc::depth::synth::{scene_from_name, SceneGenerator, SyntheticSource, H, W};
use arsandbox_tc::depth::{DepthSource, Intrinsics, RawFrame};
use arsandbox_tc::geom::{add, dot, dist, scale, transform_point, Mat4, Vec3};
use arsandbox_tc::setup::disk::NUM_BACKGROUND_FRAMES;
use arsandbox_tc::setup::projector::{self, GRID};
use arsandbox_tc::settings::Settings;
use arsandbox_tc::setup::ui::{self, BoxStep, Screen, Setup, Step, View, BOX_FRAMES, ROUND};
use std::path::PathBuf;

const WINDOW: (u32, u32) = (1024, 768);
/// The synthetic "flat" scene's sand is 2 cm above its base plane z = -100; the disc is held 1 cm above it, then
/// 18 cm above it. Whole raw units (raw = 10 x distance), so the drawn disc sits exactly at these heights.
const LOW: f64 = -97.0;
const HIGH: f64 = -80.0;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tc-setup-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// The synthetic camera over the "flat" scene, with a 6 cm disc drawn where the test holds it.
struct Camera {
    scene: SceneGenerator,
    /// Each pixel's camera-space x and y: the synthetic camera is orthographic, so they do not depend on depth.
    xy: Vec<[f64; 2]>,
    frames: u64,
}

impl Camera {
    fn new() -> Camera {
        let m = SyntheticSource::new("flat").unwrap().intrinsics().depth_projection;
        let xy = (0..W * H)
            .map(|i| transform_point(&m, [(i % W) as f64 + 0.5, (i / W) as f64 + 0.5, 1000.0]))
            .map(|p| [p[0], p[1]])
            .collect();
        Camera { scene: SceneGenerator::new(scene_from_name("flat").unwrap()), xy, frames: 0 }
    }

    fn next(&mut self, disc: Option<Vec3>) -> RawFrame {
        let mut data = self.scene.next_frame();
        if let Some(d) = disc {
            let raw = (-10.0 * d[2]).round() as u16;
            for (v, p) in data.iter_mut().zip(&self.xy) {
                if (p[0] - d[0]).hypot(p[1] - d[1]) <= 6.0 {
                    *v = raw;
                }
            }
        }
        self.frames += 1;
        RawFrame { width: W, height: H, time: self.frames as f64 / 30.0, data }
    }
}

/// A projector 2 cm above the camera and a little to the side, tilted, 900 pixels focal length, as in projector.rs's
/// tests: camera space to window pixels (y up) as a 3x4 matrix.
fn true_projector() -> [[f64; 4]; 3] {
    let (f, u0, v0) = (900.0, 512.0, 384.0);
    let (a, g) = (0.08f64, 0.03f64);
    let rx = [[1.0, 0.0, 0.0], [0.0, a.cos(), -a.sin()], [0.0, a.sin(), a.cos()]];
    let rz = [[g.cos(), -g.sin(), 0.0], [g.sin(), g.cos(), 0.0], [0.0, 0.0, 1.0]];
    let r: [Vec3; 3] = std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| rz[i][k] * rx[k][j]).sum()));
    let c = [6.0, -4.0, 2.0];
    let rows = [add(scale(r[0], f), scale(r[2], -u0)), add(scale(r[1], f), scale(r[2], -v0)), scale(r[2], -1.0)];
    rows.map(|row| [row[0], row[1], row[2], -dot(row, c)])
}

/// The camera-space point at height `z` that `h` puts on window pixel `p`.
fn under(h: &[[f64; 4]; 3], p: [f64; 2], z: f64) -> Vec3 {
    let r: [[f64; 4]; 2] = [0, 1].map(|k| std::array::from_fn(|j| h[k][j] - p[k] * h[2][j]));
    let b = r.map(|r| -(r[2] * z + r[3]));
    let det = r[0][0] * r[1][1] - r[0][1] * r[1][0];
    [(b[0] * r[1][1] - r[0][1] * b[1]) / det, (r[0][0] * b[1] - b[0] * r[1][0]) / det, z]
}

/// One frame of the set-up page, drawn without a window, with these keys pressed.
fn look(ctx: &egui::Context, s: &mut Setup, v: &mut View, keys: &[egui::Key]) {
    let events = keys
        .iter()
        .map(|&key| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() })
        .collect();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(WINDOW.0 as f32, WINDOW.1 as f32));
    let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
    ctx.run_ui(input, |ui| ui::draw(ui, s, v)).drop_without_applying_deltas();
}

fn projector_step(s: &Setup) -> &ui::ProjectorStep {
    match &s.step {
        Step::Projector(p) => p,
        _ => panic!("not in the projector step"),
    }
}

/// Holds the disc at `d` until the point is recorded; panics if two and a half seconds are not enough.
fn hold(s: &mut Setup, cam: &mut Camera, d: Vec3) {
    let i = s.target().unwrap().0;
    for _ in 0..75 {
        s.frame(cam.next(Some(d)));
        if s.target().map(|t| t.0) != Some(i) {
            return;
        }
    }
    panic!("point {} was not recorded by holding the disc still: {:?}", i + 1, projector_step(s).note);
}

#[test]
fn all_three_steps_without_a_camera() {
    let dir = temp_dir("steps");
    let source = SyntheticSource::new("flat").unwrap();
    let mut s = Setup::new(dir.clone(), &Settings::default(), &source);
    let (ctx, mut v, mut cam) = (egui::Context::default(), View::default(), Camera::new());
    ui::style(&ctx);

    // Step 1: the projector's screen, kept in projector-screen.txt.
    s.screens = vec![
        Screen { name: "DP-1".into(), size: (1920, 1080), position: (0, 0) },
        Screen { name: "HDMI-1".into(), size: (1024, 768), position: (1920, 0) },
    ];
    look(&ctx, &mut s, &mut v, &[]);
    s.choose_screen(1);
    assert_eq!(std::fs::read_to_string(dir.join(ui::SCREEN_FILE)).unwrap(), "HDMI-1\n");
    assert_eq!(Setup::new(dir.clone(), &Settings::default(), &source).chosen.as_deref(), Some("HDMI-1"));
    assert_eq!(v.fullscreen(&s, false), None);
    s.open_projector();
    assert!(matches!(s.step, Step::Screen) && s.note.as_deref().unwrap().contains("box first"), "{:?}", s.note);

    // Step 2: the box, from 60 frames of the synthetic scene.
    s.open_box();
    look(&ctx, &mut s, &mut v, &[]);
    s.take_picture();
    for _ in 0..BOX_FRAMES {
        look(&ctx, &mut s, &mut v, &[]);
        s.frame(cam.next(None));
    }
    look(&ctx, &mut s, &mut v, &[]);
    let Step::Box(BoxStep::Picture(p)) = &mut s.step else { panic!("no picture of the box") };
    assert_eq!(p.dots, [[0.5, 20.5], [511.5, 20.5], [0.5, 403.5], [511.5, 403.5]]); // the box's corner pixels
    assert!(p.ok && !p.lines.iter().any(|l| l.warning), "{:?}", p.lines);
    assert!(p.lines[0].text.contains("about 102 x 76 cm"), "{:?}", p.lines);
    // A dot dragged off its corner makes a crooked box; dragged back, the box is right again.
    p.move_dot(3, [400.0, 300.0]);
    assert!(p.lines.iter().any(|l| l.warning && l.text.contains("rectangle")), "{:?}", p.lines);
    look(&ctx, &mut s, &mut v, &[]);
    let Step::Box(BoxStep::Picture(p)) = &mut s.step else { panic!() };
    p.move_dot(3, [511.5, 403.5]);
    assert!(p.ok && !p.lines.iter().any(|l| l.warning), "{:?}", p.lines);
    s.save_box();
    assert!(matches!(s.step, Step::Box(BoxStep::Saved(_))), "{:?}", s.note);
    look(&ctx, &mut s, &mut v, &[]);
    let layout = BoxLayout::read(&dir.join(ui::LAYOUT_FILE)).unwrap();
    let plane = layout.base_plane;
    assert!(dist(plane.normal, [0.0, 0.0, 1.0]) < 1e-4 && (plane.offset + 102.0).abs() < 0.05, "{plane:?}");
    let want = [[-50.8, -38.1], [50.8, -38.1], [-50.8, 38.1], [50.8, 38.1]];
    for (c, w) in layout.corners.iter().zip(want) {
        // As the sandbox reads them: moved onto the plane lowered by the sea's 4 cm.
        assert!(dist(*c, [w[0], w[1], -102.0]) < 0.2, "{:?}", layout.corners);
    }

    // Step 3: the projector, full screen on the chosen screen unless the window has a fixed size.
    (s.window, s.monitor) = (WINDOW, "HDMI-1".into());
    s.open_projector();
    assert_eq!(v.fullscreen(&s, false).as_deref(), Some("HDMI-1"));
    assert_eq!(v.fullscreen(&s, true), None);
    assert_eq!(projector_step(&s).phase(), ui::ProjectorPhase::FitArea);
    look(&ctx, &mut s, &mut v, &[]);
    // Background frames are ignored until the safe area is confirmed.
    s.frame(cam.next(None));
    assert_eq!(projector_step(&s).background_frames, 0);
    s.confirm_area();
    assert_eq!(projector_step(&s).phase(), ui::ProjectorPhase::Background);
    let area = s.area;
    assert_eq!(projector::read_area(&dir.join(ui::AREA_FILE)).unwrap(), area);
    for n in 0..NUM_BACKGROUND_FRAMES {
        assert_eq!((s.target(), projector_step(&s).background_frames), (None, n));
        s.frame(cam.next(None));
    }
    look(&ctx, &mut s, &mut v, &[]);
    let h = true_projector();
    let mut placed = [[0.0; 3]; 2 * ROUND];
    let (mut checked_low, mut checked_backspace, mut checked_resize) = (false, false, false);
    while let Some((i, cross)) = s.target() {
        assert_eq!(cross, projector::crosshair_in(i, GRID, WINDOW, area));
        let d = under(&h, cross, if i < ROUND { LOW } else { HIGH });
        placed[i] = d;
        if i == ROUND && !checked_low {
            // The second round does not take the disc at the first height.
            for _ in 0..75 {
                s.frame(cam.next(Some(under(&h, cross, LOW))));
            }
            assert!(s.target().unwrap().0 == ROUND && projector_step(&s).too_low);
            look(&ctx, &mut s, &mut v, &[]);
            checked_low = true;
        }
        if i % 2 == 0 {
            hold(&mut s, &mut cam, d);
        } else {
            // Space records at once, from the frames held so far.
            for _ in 0..5 {
                s.frame(cam.next(Some(d)));
            }
            look(&ctx, &mut s, &mut v, &[egui::Key::Space]);
            assert_ne!(s.target().map(|t| t.0), Some(i), "{:?}", projector_step(&s).note);
        }
        if i == 3 && !checked_backspace {
            look(&ctx, &mut s, &mut v, &[egui::Key::Backspace]);
            assert_eq!(s.target().map(|t| t.0), Some(3));
            // The disc still where it was does not count again: a disc held anywhere else would go to this cross.
            for _ in 0..75 {
                s.frame(cam.next(Some(d)));
            }
            assert_eq!(s.target().map(|t| t.0), Some(3));
            // Moved over 5 cm, toward the middle so it stays inside the box.
            s.frame(cam.next(Some(add(d, [-6.0 * d[0].signum(), 0.0, 0.0]))));
            checked_backspace = true;
        }
        if i == 6 && !checked_resize {
            // A window of another size: the points made so far are wrong for it and start again.
            s.window = (800, 600);
            s.frame(cam.next(None));
            assert!(projector_step(&s).points.iter().all(Option::is_none) && s.target().map(|t| t.0) == Some(0));
            assert!(projector_step(&s).note.as_deref().is_some_and(|n| n.contains("changed size")), "{:?}", projector_step(&s).note);
            s.window = WINDOW;
            s.frame(cam.next(None));
            checked_resize = true;
        }
    }
    assert!(checked_low && checked_backspace && checked_resize);
    let misses = |s: &Setup| -> (Mat4, Vec<f64>) {
        let cal = projector_step(s).result.as_ref().expect("a solved matrix");
        let miss = |p: Vec3, want: [f64; 2]| {
            let q = projector::project(&cal.matrix, WINDOW, p);
            (q[0] - want[0]).hypot(q[1] - want[1])
        };
        let mut m: Vec<f64> = placed.iter().enumerate().map(|(i, p)| miss(*p, projector::crosshair_in(i, GRID, WINDOW, area))).collect();
        // Two heights make it right between them too.
        let between = under(&h, [700.0, 300.0], -90.0);
        m.push(miss(between, [700.0, 300.0]));
        (cal.matrix, m)
    };
    let (_, m) = misses(&s);
    assert!(m.iter().all(|e| *e < 0.5), "{m:?}");
    look(&ctx, &mut s, &mut v, &[]);

    // Redo one point, then save.
    s.redo_point(5);
    assert_eq!(s.target().map(|t| t.0), Some(5));
    hold(&mut s, &mut cam, placed[5]);
    let (matrix, m) = misses(&s);
    assert!(m.iter().all(|e| *e < 0.5), "{m:?}");
    s.save_projector();
    assert!(projector_step(&s).saved, "{:?}", projector_step(&s).note);
    look(&ctx, &mut s, &mut v, &[]);
    assert_eq!(projector::read_matrix(&dir.join(ui::MATRIX_FILE)).unwrap(), matrix);
    // projector-window.txt must still store the FULL projector window size, not the inset safe-area rect.
    assert_eq!(std::fs::read_to_string(dir.join(ui::WINDOW_FILE)).unwrap(), "window 1024 768\nscreen HDMI-1\n");
    // Full-window projector::crosshair(...) compatibility stays intact.
    assert_eq!(projector::crosshair_in(0, GRID, WINDOW, projector::SafeArea::full()), projector::crosshair(0, GRID, WINDOW));

    // Esc goes back to the box.
    look(&ctx, &mut s, &mut v, &[egui::Key::Escape]);
    assert!(matches!(s.step, Step::Box(BoxStep::Flatten)));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A camera reporting lens distortion, as a Kinect v2 does.
struct Distorted(Intrinsics);

impl DepthSource for Distorted {
    fn size(&self) -> (usize, usize) {
        (W, H)
    }
    fn intrinsics(&self) -> Intrinsics {
        self.0.clone()
    }
    fn describe(&self) -> String {
        "distorted test camera".into()
    }
    fn start(&mut self, _sink: Box<dyn FnMut(RawFrame) + Send>) {}
    fn stop(&mut self) {}
}

#[test]
fn a_camera_with_lens_distortion_gets_a_pinhole_picture() {
    // A pinhole camera, f = 365 px, its lens pulling pixels inwards: each pinhole pixel lies inside its picture.
    let f = 365.0;
    let (cx, cy) = (W as f64 / 2.0, H as f64 / 2.0);
    let m = [[1.0 / f, 0.0, 0.0, -cx / f], [0.0, 1.0 / f, 0.0, -cy / f], [0.0, 0.0, 0.0, -1.0], [0.0, 0.0, 1.0 / 64000.0, 0.0]];
    let mut intrinsics = Intrinsics { depth_projection: m, depth_lens_distortion: Default::default() };
    intrinsics.depth_lens_distortion.0[2] = -0.1;
    let dir = temp_dir("distorted");
    let mut s = Setup::new(dir.clone(), &Settings::default(), &Distorted(intrinsics));
    let mut cam = Camera::new();
    s.open_box();
    s.take_picture();
    s.frame(RawFrame { width: 4, height: 3, time: 0.0, data: vec![1000; 12] }); // another size: skipped
    for _ in 0..BOX_FRAMES - 1 {
        s.frame(cam.next(None));
    }
    assert!(matches!(&s.step, Step::Box(BoxStep::Capturing(f)) if f.len() == BOX_FRAMES - 1));
    s.frame(cam.next(None));
    let Step::Box(BoxStep::Picture(p)) = &s.step else { panic!("no picture") };
    let seen = p.cap.depth.iter().filter(|d| d.is_finite()).count();
    // The synthetic camera sees nothing outside its box: 5% of the picture.
    assert!(seen * 10 > W * H * 9, "{seen} of {} pixels", W * H);
    look(&egui::Context::default(), &mut s, &mut View::default(), &[]);
}

/// The real window under Xvfb: it starts and draws each step once. Only with ARSANDBOX_TC_GL_TESTS=1.
#[test]
fn the_window_draws_each_step() {
    if std::env::var("ARSANDBOX_TC_GL_TESTS").as_deref() != Ok("1") {
        eprintln!("skipped: set ARSANDBOX_TC_GL_TESTS=1 and run under xvfb-run to open a window");
        return;
    }
    let dir = temp_dir("window");
    let opts = ui::Options {
        source: Some("synthetic:flat".into()),
        window: Some(WINDOW),
        display: None,
        settings_dir: Some(dir.clone()),
    };
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::<&str>::new()));
    let log = seen.clone();
    let started = std::time::Instant::now();
    let driver = move |s: &mut Setup| {
        let name = match &s.step {
            Step::Screen => "screen",
            Step::Box(BoxStep::Flatten) => "flatten",
            Step::Box(BoxStep::Capturing(_)) => "capturing",
            Step::Box(BoxStep::Picture(_)) => "picture",
            Step::Box(BoxStep::Saved(_)) => "saved",
            Step::Projector(p) if p.fitting_area => "fit_area",
            Step::Projector(p) if p.background_frames < NUM_BACKGROUND_FRAMES => "background",
            Step::Projector(_) => "points",
        };
        let mut seen = log.borrow_mut();
        // Act on a step only once it has been drawn: the driver runs before the frame's drawing.
        if seen.last() != Some(&name) {
            seen.push(name);
            return true;
        }
        match name {
            "screen" => {
                assert!(!s.screens.is_empty(), "no screens");
                s.choose_screen(0);
                s.open_box();
            }
            "flatten" => s.take_picture(),
            "picture" => s.save_box(),
            "saved" => s.open_projector(),
            "fit_area" => s.confirm_area(),
            "points" => return false,
            _ => {}
        }
        started.elapsed().as_secs() < 60
    };
    ui::run_with(opts, Some(Box::new(driver))).unwrap();
    let seen = seen.borrow();
    assert_eq!(*seen, ["screen", "flatten", "capturing", "picture", "saved", "fit_area", "background", "points"]);
    assert!(dir.join(ui::LAYOUT_FILE).exists() && dir.join(ui::SCREEN_FILE).exists() && dir.join(ui::AREA_FILE).exists());
    std::fs::remove_dir_all(&dir).unwrap();
}
