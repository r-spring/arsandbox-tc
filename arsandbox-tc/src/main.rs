// AR Sandbox TC: the program's entry point.
// Copyright (C) 2026 the AR Sandbox TC authors.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use arsandbox_tc::{boxlayout::BoxLayout, depth::file::DepthFile, dump, filter};
use std::path::Path;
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

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("filter-dump") => filter_dump(&args[1..]),
        _ => Err("Usage: arsandbox-tc filter-dump ...".into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
