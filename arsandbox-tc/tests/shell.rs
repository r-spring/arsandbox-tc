// AR Sandbox TC: the program shell run as a person would (part 6, "Done when" 4 and 6). Opens a window, so only
// with ARSANDBOX_TC_GL_TESTS=1, under xvfb-run.
// Copyright (C) 2026 the AR Sandbox TC authors.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use arsandbox_tc::control;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

fn gl_tests() -> bool {
    let on = std::env::var("ARSANDBOX_TC_GL_TESTS").as_deref() == Ok("1");
    if !on {
        eprintln!("skipped: set ARSANDBOX_TC_GL_TESTS=1 and run under xvfb-run to open a window");
    }
    on
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tc-shell-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The sandbox on the synthetic source in a small window, with the default settings (a file that is not there).
fn sandbox(dir: &std::path::Path, extra: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_arsandbox-tc"));
    c.env_remove("WAYLAND_DISPLAY") // only ever the virtual X display
        .args(["--source", "synthetic:maui", "--window", "320x240", "--settings"])
        .arg(dir.join("sandbox.toml"))
        .args(extra);
    c
}

/// Stops the sandbox this test started, also when an assertion fails.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn every_command_gets_its_answer() {
    if !gl_tests() {
        return;
    }
    let dir = temp_dir("commands");
    let mut run = Running(sandbox(&dir, &["--frames", "100000"]).stdout(Stdio::piped()).spawn().unwrap());
    // Kept open to the end: the sandbox writes more lines.
    let mut out = BufReader::new(run.0.stdout.take().unwrap()).lines();
    let port: u16 = out
        .by_ref()
        .map_while(Result::ok)
        .find_map(|l| l.strip_prefix("CONTROLPORT ").map(|p| p.parse().unwrap()))
        .expect("the sandbox prints its control port");
    // The port writes bare names into the settings folder's screenshots folder, and nowhere else.
    let shot = dir.join("screenshots").join("shot one.png");
    let shot_line = "screenshot shot one.png".to_string();
    let outside = format!("screenshot {}", dir.join("outside.png").display());
    // A file that cannot be written (a folder is in its place) is logged; the sandbox goes on.
    std::fs::create_dir_all(dir.join("screenshots").join("taken.png")).unwrap();
    let cases: &[(&str, &str)] = &[
        ("waterSpeed 1.5", "ok"),
        ("waterMaxSteps 20", "ok"),
        ("waterLook classic", "ok"),
        ("get waterLook", "classic"),
        ("waterLook realistic", "ok"),
        ("waterSolver fragment", "ok"),
        ("waterSolver auto", "ok"),
        ("waterAttenuation 0.01", "ok"),
        ("rainStrength 0.5", "ok"),
        ("evaporationRate 0", "ok"),
        ("snowLine 20", "ok"),
        ("snowMelt 0.1", "ok"),
        ("addWater 0.5", "ok"),
        ("addWaterGentle -0.5", "ok"),
        ("waterClear", "ok"),
        ("colorMap ClassicRainbow.cpt", "ok"),
        ("colorMap NoSuchMap.cpt", "error"),
        ("heightMapPlane 0 0 1 -95", "ok"),
        ("heightMapPlane none", "ok"),
        ("useContourLines off", "ok"),
        ("contourLineSpacing 1.5", "ok"),
        ("get contourLineSpacing", "1.5"),
        ("get heightColorMap", "ClassicRainbow.cpt"),
        ("set waterSpeed 2", "ok"),
        ("get waterSpeed", "2.0"),
        ("set numAveragingSlots 5", "error numAveragingSlots is read at start"),
        ("ping", "pong"),
        ("ping hello", "pong hello"),
        (&shot_line, "ok"),
        (&outside, "error give a file name only"),
        ("screenshot taken.png", "ok"),
        ("ping after", "pong after"),
        ("toy 1", "error not in this version"),
        ("frobnicate", "error unknown command"),
    ];
    for (line, want) in cases {
        let got = control::send(port, line).unwrap_or_else(|e| e); // an "error ..." answer comes back as Err
        assert!(got.starts_with(want), "{line}: {got}");
    }
    // A refused colour map changed nothing.
    assert_eq!(control::send(port, "get heightColorMap").unwrap(), "ClassicRainbow.cpt");
    assert!(shot.is_file(), "the screenshot was written by the time of the next answer");
    assert!(!dir.join("outside.png").exists());
    assert_eq!(control::send(port, "quit").unwrap(), "ok");
    assert!(run.0.wait().unwrap().success());
    drop(out);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_test_run_ends_by_itself_and_writes_its_picture() {
    if !gl_tests() {
        return;
    }
    let dir = temp_dir("frames");
    let shot = dir.join("60.png");
    // Fixed step runs SyntheticLockstep deterministically so fast frames never outrun the 30 Hz live thread.
    let out = sandbox(&dir, &["--frames", "60", "--fixed-step", "0.0333333", "--screenshot"]).arg(format!("60:{}", shot.display())).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let pic = arsandbox_tc::picture::Picture::read(&shot).unwrap();
    assert_eq!((pic.width, pic.height), (320, 240));
    assert!(pic.rgb.iter().any(|&v| v > 0), "the picture is not black");
    std::fs::remove_dir_all(&dir).unwrap();
}
