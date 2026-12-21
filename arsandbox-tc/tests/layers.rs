// AR Sandbox TC: animation layers, worlds and the look editor, run as a person would. Opens windows, so only with
// ARSANDBOX_TC_GL_TESTS=1, under xvfb-run.
// Copyright (C) 2026 the AR Sandbox TC authors.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use arsandbox_tc::picture::Picture;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn gl_tests() -> bool {
    let on = std::env::var("ARSANDBOX_TC_GL_TESTS").as_deref() == Ok("1");
    if !on {
        eprintln!("skipped: set ARSANDBOX_TC_GL_TESTS=1 and run under xvfb-run to open a window");
    }
    on
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tc-layers-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("worlds")).unwrap();
    dir
}

/// The sandbox on the synthetic source for a few frames, with the settings in `dir`; it writes its last frame.
fn run(dir: &Path, extra: &[&str]) -> (Output, Picture) {
    let shot = dir.join(format!("shot-{}.png", extra.join("_").replace(['/', ' '], "-")));
    let out = Command::new(env!("CARGO_BIN_EXE_arsandbox-tc"))
        .env_remove("WAYLAND_DISPLAY") // only ever the virtual X display
        .args(["--source", "synthetic:maui", "--window", "320x240", "--fixed-step", "0.0333333", "--frames", "20", "--settings"])
        .arg(dir.join("sandbox.toml"))
        .arg("--screenshot")
        .arg(format!("20:{}", shot.display()))
        .args(extra)
        .output()
        .unwrap();
    assert!(out.status.success(), "the run failed: {}", String::from_utf8_lossy(&out.stderr));
    (out, Picture::read(&shot).unwrap())
}

fn animations() -> Vec<String> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("share/shaders/animations");
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok()?.path().file_stem().map(|s| s.to_string_lossy().to_string()))
        .filter(|n| n != "README")
        .collect();
    names.sort();
    names
}

#[test]
fn every_animation_compiles_and_shows_on_the_sand() {
    if !gl_tests() {
        return;
    }
    let dir = temp_dir("all");
    let (_, plain) = run(&dir, &[]);
    let names = animations();
    assert!(names.len() >= 12, "{names:?}");
    // Eight layers at most are drawn, so the animations go in worlds of up to eight.
    for (i, group) in names.chunks(8).enumerate() {
        let layers: String = group.iter().map(|n| format!("[[layer]]\nanimation = \"{n}\"\nopacity = 0.5\n\n")).collect();
        std::fs::write(dir.join(format!("worlds/group{i}.toml")), format!("label = \"Group {i}\"\n\n{layers}")).unwrap();
        std::fs::write(dir.join("sandbox.toml"), format!("world = \"group{i}\"\n")).unwrap();
        let (out, pic) = run(&dir, &[]);
        let log = String::from_utf8_lossy(&out.stderr);
        assert!(!log.contains("does not compile") && !log.contains("no animation") && !log.contains("cannot"), "{group:?}: {log}");
        assert_ne!(pic.rgb, plain.rgb, "{group:?} changed nothing on the sand");
    }
}

#[test]
fn worlds_change_by_command_and_the_editor_opens() {
    if !gl_tests() {
        return;
    }
    let dir = temp_dir("worlds");
    std::fs::write(dir.join("worlds/a-blue.toml"), "label = \"Blue\"\nwaterColor = [0, 0, 1]\nuseContourLines = false\n").unwrap();
    std::fs::write(dir.join("worlds/b-broken.toml"), "label = \"Broken\"\nheightColorMap = \"Wrong.cpt\"\n").unwrap();
    std::fs::write(dir.join("worlds/zz-green.toml"), "label = \"Green\"\nwaterColor = [0, 1, 0]\n\n[[layer]]\nanimation = \"Popcorn\"\n").unwrap();
    std::fs::write(dir.join("script.txt"), "1 world a-blue\n2 world b-broken\n3 previousWorld\n4 nextWorld\n").unwrap();
    let (out, _) = run(&dir, &["--editor", "--script", dir.join("script.txt").to_str().unwrap()]);
    let (stdout, log) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(stdout.contains("EDITOR open"), "{stdout}");
    // The broken world fails on its colour map and changes nothing; the program's own worlds sort between a-blue
    // and zz-green, and stepping wraps both ways.
    assert_eq!((log.matches("World a-blue").count(), log.matches("World zz-green").count()), (2, 1), "{log}");
    assert!(!log.contains("World b-broken"), "{log}");
    assert!(log.contains("Wrong.cpt"), "{log}");
}
