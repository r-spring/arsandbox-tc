// AR Sandbox TC: gl-check proof, integration test.
// Copyright (C) 2026 the AR Sandbox TC authors.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

#![cfg(target_os = "linux")]

use std::process::Command;

const CHECKS: [&str; 9] = [
    "context",
    "mrt_rgba32f_rect",
    "float_roundtrip",
    "rect_sampler_330",
    "rect_sampler_450",
    "r32f_readback_1px",
    "grid_strip",
    "timer_query",
    "srgb_default_fb",
];

#[test]
fn runs_headless_and_reports() {
    if std::env::var_os("DISPLAY").is_none() {
        eprintln!("skipped: DISPLAY is unset (run under xvfb-run -a)");
        return;
    }
    let report = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("gl-check-report.txt");
    let _ = std::fs::remove_file(&report);
    let out = Command::new(env!("CARGO_BIN_EXE_gl-check")).arg("--report").arg(&report).output().unwrap();
    let stdout = String::from_utf8(out.stdout).unwrap();
    eprintln!("{stdout}{}", String::from_utf8_lossy(&out.stderr));

    let lines: Vec<&str> = stdout.lines().collect();
    for name in CHECKS {
        let prefix = format!("CHECK {name} ");
        let hits: Vec<&&str> = lines.iter().filter(|l| l.starts_with(&prefix)).collect();
        assert_eq!(hits.len(), 1, "{name} must appear once");
        let status = hits[0][prefix.len()..].split(' ').next().unwrap();
        assert!(["PASS", "FAIL", "INFO"].contains(&status), "{name}: bad status {status:?}");
    }
    let gl = lines.iter().find(|l| l.starts_with("GL vendor=")).expect("GL line missing");
    for key in [" renderer=", " version=", " glsl="] {
        assert!(gl.contains(key), "GL line lacks{key}");
    }
    let fails = lines.iter().filter(|l| l.starts_with("CHECK ") && l.split(' ').nth(2) == Some("FAIL")).count();
    assert_eq!(out.status.code(), Some(fails as i32), "exit code must be the number of FAIL lines");
    assert_eq!(std::fs::read_to_string(&report).unwrap(), stdout, "--report must hold the same lines");
}
