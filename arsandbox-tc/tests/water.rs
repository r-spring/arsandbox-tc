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
    std::fs::remove_dir_all(&run_dir).ok();
    std::fs::remove_dir_all(&dir).ok();
}
