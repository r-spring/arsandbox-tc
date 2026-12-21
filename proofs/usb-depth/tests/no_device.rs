// AR Sandbox TC: usb-depth proof for a machine without a Kinect.
// Copyright (C) 2026 the AR Sandbox TC authors. Exercises the port of Kinect/Camera.cpp
// from Kreylos's Kinect package (kinect-5.1-fe8d8e0, GPL 2 or later).
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use std::process::Command;

/// Assumes no Kinect is plugged in.
#[test]
fn no_device_exits_2() {
    let output = Command::new(env!("CARGO_BIN_EXE_usb-depth"))
        .args(["--seconds", "1"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("No Kinect found"), "{stderr}");
}
