// AR Sandbox TC: usb-depth proof command line.
// Copyright (C) 2026 the AR Sandbox TC authors. Uses the port of Kinect/Camera.cpp
// from Kreylos's Kinect package (kinect-5.1-fe8d8e0, GPL 2 or later).
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use arsandbox_tc::depth::kinect::diagnose;
use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut seconds = 60;
    let mut out = PathBuf::from(".");
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match (arg.to_str(), args.next()) {
            (Some("--seconds"), Some(value)) => {
                let Some(value) = value.to_str().and_then(|value| value.parse::<u32>().ok()) else {
                    return usage();
                };
                seconds = value;
            }
            (Some("--out"), Some(dir)) => out = PathBuf::from(dir),
            _ => return usage(),
        }
    }
    ExitCode::from(diagnose(seconds, &out) as u8)
}

fn usage() -> ExitCode {
    eprintln!("Usage: usb-depth [--seconds N] [--out DIR]");
    ExitCode::from(64)
}
