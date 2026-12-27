// AR Sandbox TC: the program's entry point.
// Copyright (C) 2026 the AR Sandbox TC authors.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use arsandbox_tc::app::{self, Options};
use arsandbox_tc::picture::{self, Picture};
use arsandbox_tc::{boxlayout::BoxLayout, control, depth::file::DepthFile, dump, filter, log, platform, remote, settings, setup};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// `filter-dump <stream prefix> <BoxLayout.txt> <frames> <out prefix>`: the C++ reference's filter tool, in TC.
fn filter_dump(args: &[String]) -> Result<(), String> {
    let [prefix, layout, frames, out] = args else {
        return Err("Usage: arsandbox-tc filter-dump <stream prefix> <BoxLayout.txt> <frames, 1 or more> <out prefix>".into());
    };
    let frames: u64 = frames.parse().ok().filter(|n| *n >= 1).ok_or("the frame count must be 1 or more")?;
    let mut file = DepthFile::open(prefix).map_err(|e| e.to_string())?;
    let layout = BoxLayout::read(Path::new(layout)).map_err(|e| e.to_string())?;
    let (w, h) = (file.reader_size().0, file.reader_size().1);
    let correction = file.correction.as_ref().map(|c| c.per_pixel(w, h)).unwrap_or_default();
    // The elevation range of the default colour map, HeightColorMap.cpt: its first and last key.
    let mut f = filter::FrameFilter::for_sandbox(
        w,
        h,
        &filter::FilterSettings::default(),
        correction,
        &file.intrinsics.depth_projection,
        &layout.base_plane,
        (-10.0, 25.0),
    );
    for n in 1..=frames {
        let Some(raw) = file.reader.next_frame().map_err(|e| e.to_string())? else {
            return Err(format!("The depth stream {prefix}.depth ends after {} frames, but {frames} were asked for.", n - 1));
        };
        let values = f.process(&raw.data);
        dump::write(Path::new(&format!("{out}-{n}.dump")), "filtered", w, h, n, values).map_err(|e| e.to_string())?;
    }
    println!("Wrote {frames} filtered frames of {prefix} to {out}-1.dump to -{frames}.dump");
    Ok(())
}

const USAGE: &str = "Usage:
  arsandbox-tc [--source <source>] [--settings <sandbox.toml>] [--box-layout <file>] [--projector-matrix <file>]
               [--window <w>x<h>] [--display <name>] [--frames <n>] [--fixed-step <seconds>]
               [--script <file>] [--screenshot <frame>:<file.png>]... [--editor] [--cpp-edge-walls]
               [--remote [port|ip:port]] [--remote-fps <1..60>]
  arsandbox-tc --client <host[:port]> [--window <w>x<h>] [--color-map <file.cpt>]
               [--frames <n>] [--screenshot <frame>:<file.png>]...
  arsandbox-tc --setup [--source <source>] [--window <w>x<h>] [--display <name>] [--settings-dir <folder>]
  arsandbox-tc --send '<command>' [--settings <sandbox.toml>]
  arsandbox-tc camera [--seconds <n>, default 10] [--out <folder for the pictures>]
  arsandbox-tc filter-dump <stream prefix> <BoxLayout.txt> <frames> <out prefix>
  arsandbox-tc compare-pictures <a> <b> [tolerance per channel, default 2] [percent needed, default 99.5]
  arsandbox-tc compare-dumps <a.dump> <b.dump> [largest difference allowed, default 0.001]
  arsandbox-tc --version
Sources: kinect (kinect:1 for the second), synthetic:<scene>, file:<recording prefix>.";

/// The folder with `shaders/` and `etc/`: the first of `platform::share_dirs` that has them.
fn share_dir() -> PathBuf {
    platform::find_share("shaders").and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("share"))
}

/// `--send "<command>"`: one command to the running sandbox; prints its answer.
fn send(args: &[String]) -> Result<(), String> {
    let (line, file) = match args {
        [line] => (line, platform::settings_file()),
        [line, flag, file] if flag == "--settings" => (line, PathBuf::from(file)),
        _ => return Err(USAGE.into()),
    };
    // An "error ..." answer comes back as Err: printed on stderr, with a failing exit code.
    println!("{}", control::send(settings::load(&file).0.control_port, line)?);
    Ok(())
}

fn parse_run(args: &[String]) -> Result<Options, String> {
    let share = share_dir();
    let mut o = Options { shaders: share.join("shaders"), etc: share.join("etc"), ..Options::default() };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = || it.next().cloned().ok_or_else(|| format!("{a} needs a value.\n{USAGE}"));
        let bad = |v: &str| format!("{a} {v} is not understood.\n{USAGE}");
        match a.as_str() {
            "--source" => {
                let v = val()?;
                o.source = Some(v);
            }
            "--box-layout" => o.box_layout = Some(val()?.into()),
            "--projector-matrix" => o.projector_matrix = Some(val()?.into()),
            "--settings" => o.settings = Some(val()?.into()),
            "--window" => {
                let v = val()?;
                let (w, h) = v.split_once('x').ok_or_else(|| bad(&v))?;
                o.window = Some((w.parse().map_err(|_| bad(&v))?, h.parse().map_err(|_| bad(&v))?));
            }
            "--display" => o.display = Some(val()?),
            "--frames" => {
                let v = val()?;
                o.frames = Some(v.parse().ok().filter(|n| *n >= 1).ok_or_else(|| bad(&v))?);
            }
            "--fixed-step" => {
                let v = val()?;
                o.fixed_step = Some(v.parse().ok().filter(|s: &f64| s.is_finite() && *s > 0.0).ok_or_else(|| bad(&v))?);
            }
            "--script" => o.script = Some(val()?.into()),
            "--screenshot" => {
                let v = val()?;
                let (f, p) = v.split_once(':').ok_or_else(|| bad(&v))?;
                o.screenshots.push((f.parse().map_err(|_| bad(&v))?, p.into()));
            }
            "--cpp-edge-walls" => o.cpp_edge_walls = true,
            "--editor" => o.editor = true,
            "--remote" => {
                let addr = match it.clone().next() {
                    Some(next) if remote::is_listen_arg(next) => {
                        let spec = it.next().unwrap();
                        remote::parse_listen_addr(spec)?
                    }
                    _ => remote::parse_listen_addr("")?,
                };
                o.remote = Some(addr);
            }
            "--remote-fps" => {
                let v = val()?;
                let fps: u32 = v.parse().ok().filter(|n| (1..=60).contains(n)).ok_or_else(|| bad(&v))?;
                o.remote_fps = Some(fps);
            }
            _ => return Err(format!("Unknown argument {a}.\n{USAGE}")),
        }
    }
    Ok(o)
}

/// `--client <host[:port]>` and its options: standalone 3D viewer for a remote sandbox server.
fn parse_client(args: &[String]) -> Result<remote::viewer::ViewerOptions, String> {
    let share = share_dir();
    let mut target: Option<String> = None;
    let mut color_map: Option<PathBuf> = None;
    let mut window: Option<(u32, u32)> = None;
    let mut frames: Option<u64> = None;
    let mut screenshots: Vec<(u64, PathBuf)> = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = || it.next().cloned().ok_or_else(|| format!("{a} needs a value.\n{USAGE}"));
        let bad = |v: &str| format!("{a} {v} is not understood.\n{USAGE}");
        match a.as_str() {
            "--client" => target = Some(val()?),
            "--color-map" => color_map = Some(val()?.into()),
            "--window" => {
                let v = val()?;
                let size = v.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)));
                window = Some(size.filter(|&(w, h)| w > 0 && h > 0).ok_or_else(|| bad(&v))?);
            }
            "--frames" => {
                let v = val()?;
                frames = Some(v.parse().ok().filter(|n| *n >= 1).ok_or_else(|| bad(&v))?);
            }
            "--screenshot" => {
                let v = val()?;
                let (f, p) = v.split_once(':').ok_or_else(|| bad(&v))?;
                screenshots.push((f.parse().map_err(|_| bad(&v))?, p.into()));
            }
            _ => return Err(format!("Unknown argument {a}.\n{USAGE}")),
        }
    }
    let target = target.ok_or_else(|| format!("--client needs a host or host:port.\n{USAGE}"))?;
    Ok(remote::viewer::ViewerOptions { target, shaders: share.join("shaders"), color_map, window, frames, screenshots })
}

/// `--setup` and its options: the set-up screens (part 5).
fn parse_setup(args: &[String]) -> Result<setup::ui::Options, String> {
    let mut o = setup::ui::Options::default();
    let mut it = args.iter().filter(|a| *a != "--setup");
    while let Some(a) = it.next() {
        let mut val = || it.next().cloned().ok_or_else(|| format!("{a} needs a value.\n{USAGE}"));
        match a.as_str() {
            "--source" => o.source = Some(val()?),
            "--window" => {
                let v = val()?;
                let size = v.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)));
                o.window = Some(size.filter(|&(w, h)| w > 0 && h > 0).ok_or_else(|| format!("{a} {v} is not understood.\n{USAGE}"))?);
            }
            "--display" => o.display = Some(val()?),
            "--settings-dir" => o.settings_dir = Some(val()?.into()),
            _ => return Err(format!("Unknown argument {a}.\n{USAGE}")),
        }
    }
    Ok(o)
}

fn compare_pictures(args: &[String]) -> Result<(), String> {
    let num = |s: &String| s.parse::<f64>().ok().filter(|v| v.is_finite()).ok_or_else(|| format!("{s} is not a number.\n{USAGE}"));
    let (a, b, tol, need) = match args {
        [a, b] => (a, b, 2.0, 99.5),
        [a, b, t] => (a, b, num(t)?, 99.5),
        [a, b, t, n] => (a, b, num(t)?, num(n)?),
        _ => return Err(USAGE.into()),
    };
    let c = picture::compare(&Picture::read(Path::new(a))?, &Picture::read(Path::new(b))?, tol.clamp(0.0, 255.0) as u8)?;
    let pct = c.within * 100.0;
    println!("{} within {tol}: {pct:.4}% of pixels (need {need}%); largest difference {}", if pct >= need { "PASS" } else { "FAIL" }, c.max_diff);
    if pct >= need { Ok(()) } else { Err(format!("{a} and {b} differ")) }
}

fn compare_dumps(args: &[String]) -> Result<(), String> {
    let (a, b, limit) = match args {
        [a, b] => (a, b, 0.001f32),
        [a, b, l] => (a, b, l.parse::<f32>().ok().filter(|v| v.is_finite() && *v >= 0.0).ok_or_else(|| format!("{l} is not a number.\n{USAGE}"))?),
        _ => return Err(USAGE.into()),
    };
    let (da, db) = (dump::read(Path::new(a)).map_err(|e| e.to_string())?, dump::read(Path::new(b)).map_err(|e| e.to_string())?);
    if (da.width, da.height) != (db.width, db.height) {
        return Err(format!("The dumps differ in size: {}x{} and {}x{}", da.width, da.height, db.width, db.height));
    }
    let (mut max, mut at, mut differ) = (0.0f32, 0usize, 0usize);
    for (i, (x, y)) in da.values.iter().zip(&db.values).enumerate() {
        let d = if x.is_nan() != y.is_nan() { f32::INFINITY } else { (x - y).abs() };
        if d > max {
            max = d;
            at = i;
        }
        differ += usize::from(x.to_bits() != y.to_bits());
    }
    let ok = max <= limit;
    println!(
        "{} largest difference {max} (limit {limit}) at cell ({}, {}); {differ} of {} cells not bit-identical",
        if ok { "PASS" } else { "FAIL" },
        at % da.width,
        at / da.width,
        da.values.len()
    );
    if ok { Ok(()) } else { Err(format!("{a} and {b} differ")) }
}

/// `camera`: the Kinect diagnosis (part 1). Exit code 0 when depth arrives; see `depth::kinect::diagnose`.
fn camera(args: &[String]) -> ExitCode {
    let (mut seconds, mut out) = (10u32, PathBuf::from("."));
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match (a.as_str(), it.next()) {
            ("--seconds", Some(v)) if v.parse::<u32>().is_ok() => seconds = v.parse().unwrap(),
            ("--out", Some(v)) => out = PathBuf::from(v),
            _ => {
                eprintln!("{USAGE}");
                return ExitCode::from(64);
            }
        }
    }
    ExitCode::from(arsandbox_tc::depth::kinect::diagnose(seconds, &out).clamp(0, 255) as u8)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // The sandbox, the set-up and the camera check open the log and say what started; the quick tools stay quiet.
    let tool = matches!(args.first().map(String::as_str), Some("filter-dump" | "compare-pictures" | "compare-dumps" | "--send" | "--version" | "--help" | "-h"));
    if !tool {
        if let Err(e) = log::init(&platform::log_file()) {
            eprintln!("Cannot write the log {}: {e}", platform::log_file().display());
        }
    }
    if !tool && args.first().map(String::as_str) != Some("camera") {
        platform::leave_own_console();
    }
    if !tool {
        log::info(&format!("arsandbox-tc {} on {} {}: {}", env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH, args.join(" ")));
    }
    if args.first().map(String::as_str) == Some("camera") {
        return camera(&args[1..]);
    }
    let result = match args.first().map(String::as_str) {
        Some("filter-dump") => filter_dump(&args[1..]),
        Some("compare-pictures") => compare_pictures(&args[1..]),
        Some("compare-dumps") => compare_dumps(&args[1..]),
        Some("--send") => send(&args[1..]),
        Some("--version") => {
            println!("arsandbox-tc {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some("--help" | "-h") => {
            println!("{USAGE}");
            Ok(())
        }
        _ if args.iter().any(|a| a == "--client") => parse_client(&args).and_then(remote::viewer::run),
        _ if args.iter().any(|a| a == "--setup") => parse_setup(&args).and_then(setup::ui::run),
        _ => parse_run(&args).and_then(app::run),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            // In the log too, unless a quick tool failed: the set-up from a menu has no terminal to show it.
            if tool { eprintln!("{e}") } else { log::warn(&e) }
            ExitCode::FAILURE
        }
    }
}
