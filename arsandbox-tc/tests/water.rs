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
/// volume changes by less than 0.1% over 1,000 sub-steps.
///
/// Known to fail today, on purpose: the C++ edge walls are open boundaries (see `dry_boundary` in water.rs), and
/// TC copies them bit for bit, so the volume grows by 3.0%. This goes green when the walls are made closed.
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
    assert!(change.abs() < 0.001, "the volume changed by {:.4}% (C++ edge walls leak; see dry_boundary in water.rs)", change * 100.0);
    std::fs::remove_dir_all(&dir).ok();
}
