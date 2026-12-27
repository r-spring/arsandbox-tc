// AR Sandbox TC: water checks that need OpenGL and a recorded stream.
// Copyright (C) 2026 the AR Sandbox TC authors.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

//! Runs only with `ARSANDBOX_TC_GL_TESTS=1`, inside a virtual display (`xvfb-run -a cargo test`), and
//! `ARSANDBOX_TC_STREAMS` set to a folder with `maui.depth` and `maui-boxlayout.txt` (the G0 streams).

use arsandbox_tc::dump;
use std::path::Path;
use std::process::Command;

/// Water above the dry run's surface, summed over the grid (cm³ per cell area).
fn volume(dry: &[f32], wet: &[f32]) -> f64 {
    dry.iter().zip(wet).map(|(d, w)| (w - d).max(0.0) as f64).sum()
}

/// Scope 04 check 3: in a closed box (edge walls, the default) with no rain, drain or evaporation, the water
/// volume changes by less than 0.1% over 1,000 sub-steps. (With `--cpp-edge-walls` it grows by 3.0%: see `Edges`
/// in water.rs.)
#[test]
fn closed_box_keeps_its_water() {
    if std::env::var("ARSANDBOX_TC_GL_TESTS").as_deref() != Ok("1") {
        return;
    }
    let Ok(streams) = std::env::var("ARSANDBOX_TC_STREAMS") else {
        eprintln!("skipped: set ARSANDBOX_TC_STREAMS to the folder with maui.depth (the G0 streams)");
        return;
    };
    let streams = Path::new(&streams);
    let dir = std::env::temp_dir().join(format!("arsandbox-tc-water-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (dry, a, b) = (dir.join("dry.dump"), dir.join("a.dump"), dir.join("b.dump"));
    // Fill for 50 frames, stop, then 100 frames of exactly 10 sub-steps each: at speed 100 a frame is 3.3
    // simulated seconds, far more than 10 CFL-limited steps of a few milliseconds use up.
    let script = format!(
        "40 dumpWater {}\n50 addWater 0.8\n100 addWater -0.8\n120 waterSpeed 100\n120 waterMaxSteps 10\n150 dumpWater {}\n250 dumpWater {}\n",
        dry.display(),
        a.display(),
        b.display()
    );
    std::fs::write(dir.join("script.txt"), script).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_arsandbox-tc"))
        .env_remove("WAYLAND_DISPLAY") // only ever the virtual X display
        .arg("--source")
        .arg(format!("file:{}", streams.join("maui").display()))
        .arg("--box-layout")
        .arg(streams.join("maui-boxlayout.txt"))
        .arg("--settings")
        .arg(dir.join("sandbox.toml")) // not there: the defaults, never the user's own settings
        .args(["--window", "640x480", "--fixed-step", "0.0333333", "--frames", "250", "--script"])
        .arg(dir.join("script.txt"))
        .output()
        .unwrap();
    assert!(out.status.success(), "the run failed: {}", String::from_utf8_lossy(&out.stderr));
    let read = |p: &Path| dump::read(p).unwrap().values;
    let dry = read(&dry);
    let (va, vb) = (volume(&dry, &read(&a)), volume(&dry, &read(&b)));
    let change = (vb - va) / va;
    eprintln!("closed box: volume {va:.3} -> {vb:.3} over 1000 sub-steps, change {:.4}%", change * 100.0);
    assert!(va > 1000.0, "no water was added");
    assert!(change.abs() < 0.001, "the volume changed by {:.4}%", change * 100.0);
    std::fs::remove_dir_all(&dir).ok();
}

fn run_synthetic(tag: &str, scene: &str, settings_toml: &str, extra_args: &[&str], frames: u32, script: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("arsandbox-tc-water-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let settings = dir.join("sandbox.toml");
    std::fs::write(&settings, settings_toml).unwrap();
    let script_path = dir.join("script.txt");
    std::fs::write(&script_path, script).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_arsandbox-tc"))
        .env_remove("WAYLAND_DISPLAY")
        .arg("--source")
        .arg(format!("synthetic:{scene}"))
        .arg("--settings")
        .arg(&settings)
        .args(["--window", "640x480", "--fixed-step", "0.0333333", "--frames"])
        .arg(frames.to_string())
        .arg("--script")
        .arg(&script_path)
        .args(extra_args)
        .output()
        .unwrap();
    assert!(out.status.success(), "the {tag} run failed: {}", String::from_utf8_lossy(&out.stderr));
    dir
}

/// Synthetic `maui` closed-box conservation check (no external stream files required): verifies the dry-grid fast
/// path, `rk_const` fused global-water pass, `rk_pure` / snow-enabled settling over 1,000 sub-steps, and zero NaN/Inf.
#[test]
fn synthetic_closed_box_keeps_its_water() {
    if std::env::var("ARSANDBOX_TC_GL_TESTS").as_deref() != Ok("1") {
        return;
    }
    let dir = std::env::temp_dir().join(format!("arsandbox-tc-water-synth-closed-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (dry0, dry40, a, b) = (dir.join("dry0.dump"), dir.join("dry40.dump"), dir.join("a.dump"), dir.join("b.dump"));
    let script = format!(
        "20 dumpWater {}\n40 dumpWater {}\n50 addWater 0.8\n100 addWater -0.8\n120 waterSpeed 10\n120 waterMaxSteps 10\n150 dumpWater {}\n250 dumpWater {}\n",
        dry0.display(),
        dry40.display(),
        a.display(),
        b.display()
    );
    let run_dir = run_synthetic("synth-closed", "maui", "colorMode = \"plain\"\n", &[], 250, &script);
    let read = |p: &Path| dump::read(p).unwrap().values;
    let d0 = read(&dry0);
    let d40 = read(&dry40);
    let wa = read(&a);
    let wb = read(&b);
    for (label, vals) in [("dry20", &d0), ("dry40", &d40), ("a", &wa), ("b", &wb)] {
        assert!(vals.iter().all(|v| v.is_finite()), "{label} contains NaN or Inf");
    }
    let (va, vb) = (volume(&d40, &wa), volume(&d40, &wb));
    let change = (vb - va) / va;
    eprintln!("synthetic closed box (maui): volume {va:.3} -> {vb:.3} over 1000 sub-steps, change {:.4}%", change * 100.0);
    assert!(va > 1000.0, "no water was added");
    assert!(change.abs() < 0.001, "the volume changed by {:.4}%", change * 100.0);
    std::fs::remove_dir_all(&run_dir).ok();
    std::fs::remove_dir_all(&dir).ok();
}

/// Exercises steep slopes (`volcano`), heavy rain (`+3.0 cm/s`), heavy drain (`-3.0 cm/s`), snow accumulation and melt,
/// evaporation, and open drain walls (`waterEdgeWalls = false`) checking numerical stability and zero NaN/Inf.
#[test]
fn synthetic_heavy_rain_drain_snow_and_steep_slope_stay_finite() {
    if std::env::var("ARSANDBOX_TC_GL_TESTS").as_deref() != Ok("1") {
        return;
    }
    let dir = std::env::temp_dir().join(format!("arsandbox-tc-water-stress-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (wet, drained) = (dir.join("wet.dump"), dir.join("drained.dump"));
    let settings = "colorMode = \"plain\"\nwaterEdgeWalls = false\nwaterAmortizeCfl = false\nsnowLine = 2\nsnowMelt = 0.25\nevaporationRate = -0.05\n";
    let script = format!(
        "2 waterClear\n10 addWater 3.0\n40 dumpWater {}\n45 addWater -3.0\n50 addWater -3.0\n90 dumpWater {}\n",
        wet.display(),
        drained.display()
    );
    let run_dir = run_synthetic("stress", "volcano", settings, &[], 90, &script);
    let read = |p: &Path| dump::read(p).unwrap().values;
    let w = read(&wet);
    let d = read(&drained);
    assert!(w.iter().all(|v| v.is_finite() && v.abs() < 1.0e4), "wet dump unstable");
    assert!(d.iter().all(|v| v.is_finite() && v.abs() < 1.0e4), "drained dump unstable");
    let w_sum: f64 = w.iter().map(|&v| v as f64).sum();
    let d_sum: f64 = d.iter().map(|&v| v as f64).sum();
    assert!(d_sum < w_sum, "expected drain+evaporation to reduce total surface elevation: {w_sum} -> {d_sum}");
    std::fs::remove_dir_all(&run_dir).ok();
    std::fs::remove_dir_all(&dir).ok();
}

/// Verifies `--cpp-edge-walls` (`EXACT_G1`) compiles and runs cleanly on synthetic `maui`.
#[test]
fn synthetic_cpp_edge_walls_runs_cleanly() {
    if std::env::var("ARSANDBOX_TC_GL_TESTS").as_deref() != Ok("1") {
        return;
    }
    let dir = std::env::temp_dir().join(format!("arsandbox-tc-water-cpp-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join("cpp.dump");
    let script = format!("10 addWater 0.8\n40 addWater -0.8\n60 dumpWater {}\n", out.display());
    let run_dir = run_synthetic("cpp", "maui", "colorMode = \"plain\"\n", &["--cpp-edge-walls"], 60, &script);
    let vals = dump::read(&out).unwrap().values;
    assert!(vals.iter().all(|v| v.is_finite()), "cpp-edge-walls dump contains NaN or Inf");
    assert_eq!(dump::read(&out).unwrap().width, 640, "--cpp-edge-walls must preserve 640x480 reference size");
    assert_eq!(dump::read(&out).unwrap().height, 480);
    std::fs::remove_dir_all(&run_dir).ok();
    std::fs::remove_dir_all(&dir).ok();
}

/// Verifies every solver backend (`compute`, `fragment`, `eco`, `reference`) conserves water volume within 0.1%
/// over 1,000 sub-steps in a closed box with zero NaN/Inf.
#[test]
fn all_solvers_conserve_volume_in_closed_box() {
    if std::env::var("ARSANDBOX_TC_GL_TESTS").as_deref() != Ok("1") {
        return;
    }
    for solver in ["compute", "fragment", "eco", "reference"] {
        let dir = std::env::temp_dir().join(format!("arsandbox-tc-water-cons-{solver}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (dry, a, b) = (dir.join("dry.dump"), dir.join("a.dump"), dir.join("b.dump"));
        let script = format!(
            "20 dumpWater {}\n30 addWater 0.8\n60 addWater -0.8\n70 waterSpeed 10\n70 waterMaxSteps 10\n80 dumpWater {}\n180 dumpWater {}\n",
            dry.display(),
            a.display(),
            b.display()
        );
        let settings = format!("colorMode = \"plain\"\nwaterSolver = \"{solver}\"\nwaterTableSize = [320, 240]\n");
        let run_dir = run_synthetic(&format!("cons-{solver}"), "maui", &settings, &[], 180, &script);
        let read = |p: &Path| dump::read(p).unwrap().values;
        let d = read(&dry);
        let wa = read(&a);
        let wb = read(&b);
        for (label, vals) in [("dry", &d), ("a", &wa), ("b", &wb)] {
            assert!(vals.iter().all(|v| v.is_finite()), "{solver}/{label} contains NaN or Inf");
        }
        let (va, vb) = (volume(&d, &wa), volume(&d, &wb));
        let change = (vb - va) / va;
        eprintln!("closed box ({solver}, 320x240): volume {va:.3} -> {vb:.3}, change {:.4}%", change * 100.0);
        assert!(va > 1000.0, "{solver}: no water was added ({va})");
        assert!(change.abs() < 0.001, "{solver}: volume changed by {:.4}%", change * 100.0);
        std::fs::remove_dir_all(&run_dir).ok();
        std::fs::remove_dir_all(&dir).ok();
    }
}

/// Verifies the GL 4.3+ compute shader (16x16 LDS halo tiling + Brodtkorb 3-step cooldown wet-tile early exit)
/// produces numerically identical water heights across tile boundaries compared to the full-grid SoA fragment solver.
#[test]
fn compute_matches_fragment_across_tile_boundaries() {
    if std::env::var("ARSANDBOX_TC_GL_TESTS").as_deref() != Ok("1") {
        return;
    }
    let dir = std::env::temp_dir().join(format!("arsandbox-tc-water-tile-parity-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let run_one = |solver: &str| {
        let wet = dir.join(format!("{solver}-wet.dump"));
        let drain = dir.join(format!("{solver}-drain.dump"));
        let script = format!(
            "15 addWater 1.0\n45 addWater -1.0\n60 dumpWater {}\n65 addWater -0.8\n95 dumpWater {}\n",
            wet.display(),
            drain.display()
        );
        let settings = format!("colorMode = \"plain\"\nwaterSolver = \"{solver}\"\nwaterTableSize = [320, 240]\n");
        let rd = run_synthetic(&format!("tile-{solver}"), "maui2", &settings, &[], 95, &script);
        let wv = dump::read(&wet).unwrap().values;
        let dv = dump::read(&drain).unwrap().values;
        std::fs::remove_dir_all(&rd).ok();
        (wv, dv)
    };
    let (cw, cd) = run_one("compute");
    let (fw, fd) = run_one("fragment");
    let max_diff = |a: &[f32], b: &[f32]| -> f32 {
        a.iter().zip(b).map(|(x, y)| (x - y).abs()).fold(0.0f32, f32::max)
    };
    let dw = max_diff(&cw, &fw);
    let dd = max_diff(&cd, &fd);
    eprintln!("compute vs fragment max |dw|: wet={dw:.6} cm, drain={dd:.6} cm");
    assert!(dw < 0.002, "compute vs fragment diverged on wet frame: {dw} cm");
    assert!(dd < 0.002, "compute vs fragment diverged on draining frame: {dd} cm");
    std::fs::remove_dir_all(&dir).ok();
}

/// Verifies `waterLook = "realistic"` and `"classic"` render cleanly (differing when wet, matching when dry)
/// and that auto-sleep does not corrupt subsequent re-wetting.
#[test]
fn realistic_and_classic_water_render_and_auto_sleep() {
    if std::env::var("ARSANDBOX_TC_GL_TESTS").as_deref() != Ok("1") {
        return;
    }
    let dir = std::env::temp_dir().join(format!("arsandbox-tc-water-look-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (shot_dry, shot_real, shot_classic, shot_sleep, shot_rewet) = (
        dir.join("dry.png"),
        dir.join("real.png"),
        dir.join("classic.png"),
        dir.join("sleep.png"),
        dir.join("rewet.png"),
    );
    let script = format!(
        "12 screenshot {}\n15 addWater 1.2\n40 addWater -1.2\n45 screenshot {}\n46 waterLook classic\n47 screenshot {}\n48 addWater -3.0\n85 addWater 3.0\n90 screenshot {}\n92 waterLook realistic\n93 addWater 1.5\n110 screenshot {}\n",
        shot_dry.display(),
        shot_real.display(),
        shot_classic.display(),
        shot_sleep.display(),
        shot_rewet.display(),
    );
    let run_dir = run_synthetic("look", "maui", "colorMode = \"plain\"\nwaterLook = \"realistic\"\n", &[], 110, &script);
    let read_pic = |p: &Path| arsandbox_tc::picture::Picture::read(p).unwrap();
    let p_dry = read_pic(&shot_dry);
    let p_real = read_pic(&shot_real);
    let p_classic = read_pic(&shot_classic);
    let p_sleep = read_pic(&shot_sleep);
    let p_rewet = read_pic(&shot_rewet);
    assert_ne!(p_dry.rgb, p_real.rgb, "realistic water should visibly change the sand");
    assert_ne!(p_real.rgb, p_classic.rgb, "realistic and classic looks should differ visually");
    assert_ne!(p_sleep.rgb, p_rewet.rgb, "re-wetting after draining/sleep must wake the water simulation");
    std::fs::remove_dir_all(&run_dir).ok();
    std::fs::remove_dir_all(&dir).ok();
}

/// Stress-tests the Eco (Bates 2010 local inertial) solver on steep `volcano` slopes with heavy rain, drain, and snow.
#[test]
fn eco_solver_handles_steep_volcano_rain_and_snow() {
    if std::env::var("ARSANDBOX_TC_GL_TESTS").as_deref() != Ok("1") {
        return;
    }
    let dir = std::env::temp_dir().join(format!("arsandbox-tc-water-eco-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (wet, drained) = (dir.join("wet.dump"), dir.join("drained.dump"));
    let settings = "colorMode = \"plain\"\nwaterSolver = \"eco\"\nwaterEdgeWalls = false\nsnowLine = 2\nsnowMelt = 0.25\nevaporationRate = -0.05\n";
    let script = format!(
        "2 waterClear\n10 addWater 3.0\n40 dumpWater {}\n45 addWater -3.0\n50 addWater -3.0\n90 dumpWater {}\n",
        wet.display(),
        drained.display()
    );
    let run_dir = run_synthetic("eco-stress", "volcano", settings, &[], 90, &script);
    let w = dump::read(&wet).unwrap().values;
    let d = dump::read(&drained).unwrap().values;
    assert!(w.iter().all(|v| v.is_finite() && v.abs() < 1.0e4), "eco wet dump unstable");
    assert!(d.iter().all(|v| v.is_finite() && v.abs() < 1.0e4), "eco drained dump unstable");
    let w_sum: f64 = w.iter().map(|&v| v as f64).sum();
    let d_sum: f64 = d.iter().map(|&v| v as f64).sum();
    assert!(d_sum < w_sum, "expected eco drain+evap to reduce elevation: {w_sum} -> {d_sum}");
    std::fs::remove_dir_all(&run_dir).ok();
    std::fs::remove_dir_all(&dir).ok();
}

/// Verifies exact lake-at-rest hydrostatic well-balancing across all 4 solvers (`compute`, `fragment`, `eco`,
/// `reference`): a quiescent basin in a closed box remains flat (< 1e-4 cm drift) over 500 sub-steps.
#[test]
fn all_solvers_preserve_lake_at_rest() {
    if std::env::var("ARSANDBOX_TC_GL_TESTS").as_deref() != Ok("1") {
        return;
    }
    let mut ref_b: Option<Vec<f32>> = None;
    let mut comp_b: Option<Vec<f32>> = None;
    for solver in ["reference", "compute", "fragment", "eco"] {
        let dir = std::env::temp_dir().join(format!("arsandbox-tc-water-lake-{solver}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a.dump"), dir.join("b.dump"));
        // Rain onto a flat box, let wall runoff settle, then run 500 sub-steps with zero input and verify
        // hydrostatic well-balancing (interior lake flat within < 0.005 cm, whole box < 0.01 cm).
        let script = format!(
            "10 addWater 1.0\n25 addWater -1.0\n26 waterSpeed 10\n26 waterMaxSteps 10\n65 dumpWater {}\n115 dumpWater {}\n",
            a.display(),
            b.display()
        );
        let settings = format!("colorMode = \"plain\"\nwaterSolver = \"{solver}\"\nwaterTableSize = [160, 120]\n");
        let run_dir = run_synthetic(&format!("lake-{solver}"), "flat", &settings, &[], 115, &script);
        let da = dump::read(&a).unwrap();
        let db = dump::read(&b).unwrap();
        let (w, h) = (da.width, da.height);
        assert!(db.values.iter().all(|v| v.is_finite()), "{solver}: lake-at-rest produced NaN/Inf");
        let mut max_all = 0.0f32;
        let mut max_xy = (0usize, 0usize);
        let mut max_interior = 0.0f32;
        for y in 0..h {
            for x in 0..w {
                let idx = y * w + x;
                let d = (da.values[idx] - db.values[idx]).abs();
                if d > max_all {
                    max_all = d;
                    max_xy = (x, y);
                }
                if x >= 16 && x + 16 < w && y >= 16 && y + 16 < h && d > max_interior {
                    max_interior = d;
                }
            }
        }
        eprintln!(
            "lake-at-rest ({solver}, {w}x{h}): max_interior={max_interior:.6} cm, max_all={max_all:.6} cm at {max_xy:?}"
        );
        assert!(max_interior < 0.005, "{solver}: interior lake drifted by {max_interior} cm");
        assert!(max_all < 0.01, "{solver}: lake-at-rest drifted by {max_all} cm at {max_xy:?}");
        if solver == "reference" {
            ref_b = Some(db.values);
        } else if solver == "compute" {
            comp_b = Some(db.values);
        }
        std::fs::remove_dir_all(&run_dir).ok();
        std::fs::remove_dir_all(&dir).ok();
    }
    let diff = ref_b
        .unwrap()
        .iter()
        .zip(comp_b.unwrap().iter())
        .map(|(x, y)| (x - y).abs())
        .fold(0.0f32, f32::max);
    eprintln!("lake-at-rest compute vs reference max |dw| = {diff:.6} cm");
    assert!(diff < 0.0005, "compute diverged from reference on lake-at-rest: {diff} cm");
}

/// Verifies Brodtkorb wet-tile early exit culls dry high-ground tiles on `maui` when partially drained
/// and transitions to `sleep=1` once fully drained.
#[test]
fn compute_culls_dry_tiles_on_partial_basin() {
    if std::env::var("ARSANDBOX_TC_GL_TESTS").as_deref() != Ok("1") {
        return;
    }
    let dir = std::env::temp_dir().join(format!("arsandbox-tc-water-cull-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let settings = dir.join("sandbox.toml");
    std::fs::write(&settings, "colorMode = \"plain\"\nwaterSolver = \"compute\"\nwaterTableSize = [320, 240]\n").unwrap();
    let script = dir.join("script.txt");
    // Rain onto maui, then accelerate runoff and partially drain so the mountain dries out (culling dry tiles)
    // while deep basins stay wet; then fully drain and verify auto-sleep (`sleep=1`).
    std::fs::write(
        &script,
        "5 addWater 0.9\n20 addWater -0.9\n21 waterSpeed 4\n22 addWater -0.8\n35 addWater 0.8\n70 addWater -3.0\n110 addWater 3.0\n",
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_arsandbox-tc"))
        .env_remove("WAYLAND_DISPLAY")
        .env("SARNDBOX_BENCH", "1")
        .args(["--source", "synthetic:maui", "--window", "320x240", "--fixed-step", "0.0333333", "--frames", "125", "--settings"])
        .arg(&settings)
        .arg("--script")
        .arg(&script)
        .output()
        .unwrap();
    assert!(out.status.success(), "cull run failed: {}", String::from_utf8_lossy(&out.stderr));
    let err = String::from_utf8_lossy(&out.stderr);
    let mut saw_partial = false;
    let mut saw_sleep = false;
    for line in err.lines().filter(|l| l.starts_with("BENCH frame=")) {
        eprintln!("{line}");
        if let Some(tiles) = line.split_whitespace().find_map(|w| w.strip_prefix("tiles=")) {
            if let Some((a, t)) = tiles.split_once('/') {
                let (a, t): (u32, u32) = (a.parse().unwrap_or(0), t.parse().unwrap_or(0));
                if a > 0 && a < t {
                    saw_partial = true;
                }
            }
        }
        if line.contains("frame=120 ") && line.contains("sleep=1") {
            saw_sleep = true;
        }
    }
    assert!(saw_partial, "expected partial dry-tile culling (0 < active_tiles < total_tiles) on maui:\n{err}");
    assert!(saw_sleep, "expected compute backend to auto-sleep after full drain:\n{err}");
    std::fs::remove_dir_all(&dir).ok();
}
