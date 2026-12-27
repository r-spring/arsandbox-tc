// AR Sandbox TC: end-to-end live-view streaming test (`--stream` server + `--view` client).
// Opens OpenGL windows, so only runs with ARSANDBOX_TC_GL_TESTS=1 under xvfb-run.
// Copyright (C) 2026 the AR Sandbox TC authors.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use arsandbox_tc::picture::Picture;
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
    let dir = std::env::temp_dir().join(format!("tc-stream-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn server_streams_live_sandbox_to_viewer() {
    if !gl_tests() {
        return;
    }
    let dir = temp_dir("e2e");
    let shot = dir.join("live.png");
    std::fs::write(dir.join("sandbox.toml"), "streamFps = 30\n").unwrap();

    let mut srv = Running(
        Command::new(env!("CARGO_BIN_EXE_arsandbox-tc"))
            .env_remove("WAYLAND_DISPLAY")
            .args([
                "--source",
                "synthetic:maui",
                "--window",
                "320x240",
                "--fixed-step",
                "0.0333333",
                "--stream",
                "127.0.0.1:0",
                "--frames",
                "100000",
                "--settings",
            ])
            .arg(dir.join("sandbox.toml"))
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );

    let out = BufReader::new(srv.0.stdout.take().unwrap()).lines();
    let stream_addr = out
        .map_while(Result::ok)
        .find_map(|l| l.strip_prefix("STREAMPORT ").map(str::to_string))
        .expect("the sandbox prints its STREAMPORT");

    // Wait for the server to stream past the filter warm-up (10 frames) and confirm a non-solid rendered frame arrives.
    let status = Command::new(env!("CARGO_BIN_EXE_arsandbox-tc"))
        .env_remove("WAYLAND_DISPLAY")
        .args(["--view", &stream_addr, "--window", "320x240", "--frames", "25", "--screenshot"])
        .arg(format!("25:{}", shot.display()))
        .status()
        .unwrap();
    assert!(status.success(), "viewer exited with {status}");

    let pic = Picture::read(&shot).expect("viewer saved a valid PNG");
    assert_eq!((pic.width, pic.height), (320, 240));
    let first = &pic.rgb[0..3];
    let distinct = pic.rgb.chunks_exact(3).any(|p| p != first);
    assert!(distinct, "streamed frame must contain rendered terrain, not a solid color");
    if let Ok(copy_to) = std::env::var("ARSANDBOX_TC_STREAM_PREVIEW") {
        let _ = std::fs::copy(&shot, copy_to);
    }

    drop(srv);
    std::fs::remove_dir_all(&dir).unwrap();
}
