// AR Sandbox TC: screenshots (PNG) and picture comparison for the checks against the C++ program.
// Copyright (C) 2026 the AR Sandbox TC authors.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use std::path::Path;

/// An RGB picture, top row first.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub rgb: Vec<u8>,
}

impl Picture {
    pub fn write_png(&self, path: &Path) -> Result<(), String> {
        let mut bytes = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut bytes, self.width as u32, self.height as u32);
            enc.set_color(png::ColorType::Rgb);
            enc.set_depth(png::BitDepth::Eight);
            let mut w = enc.write_header().map_err(|e| e.to_string())?;
            w.write_image_data(&self.rgb).map_err(|e| e.to_string())?;
        }
        crate::dump::write_atomic(path, &[], &bytes).map_err(|e| format!("Cannot write the picture {}: {e}", path.display()))
    }

    /// Reads a PNG (8-bit RGB or RGBA) or a binary PPM (P6, maximum 255), the C++ reference's format.
    pub fn read(path: &Path) -> Result<Picture, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("Cannot read the picture {}: {e}", path.display()))?;
        let bad = |what: &str| format!("{} is not a picture this tool reads: {what}", path.display());
        if bytes.starts_with(b"P6") {
            let mut fields = Vec::new();
            let mut i = 2;
            while fields.len() < 3 {
                while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                let start = i;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                let n: usize = std::str::from_utf8(&bytes[start..i]).ok().and_then(|s| s.parse().ok()).ok_or_else(|| bad("PPM header"))?;
                fields.push(n);
            }
            let (w, h) = (fields[0], fields[1]);
            let data = bytes.get(i + 1..i + 1 + w * h * 3).ok_or_else(|| bad("PPM too short"))?;
            if fields[2] != 255 {
                return Err(bad("PPM not 8-bit"));
            }
            return Ok(Picture { width: w, height: h, rgb: data.to_vec() });
        }
        let mut dec = png::Decoder::new(std::io::Cursor::new(bytes));
        dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut r = dec.read_info().map_err(|e| bad(&e.to_string()))?;
        let mut buf = vec![0; r.output_buffer_size().ok_or_else(|| bad("too large"))?];
        let info = r.next_frame(&mut buf).map_err(|e| bad(&e.to_string()))?;
        let (w, h) = (info.width as usize, info.height as usize);
        let rgb = match info.color_type {
            png::ColorType::Rgb => buf[..w * h * 3].to_vec(),
            png::ColorType::Rgba => buf[..w * h * 4].chunks(4).flat_map(|p| [p[0], p[1], p[2]]).collect(),
            other => return Err(bad(&format!("colour type {other:?}"))),
        };
        Ok(Picture { width: w, height: h, rgb })
    }
}

/// How far two pictures differ: the share of pixels with every channel within `tolerance`, and the largest
/// difference in any channel.
#[derive(Debug, PartialEq)]
pub struct Comparison {
    pub within: f64,
    pub max_diff: u8,
}

pub fn compare(a: &Picture, b: &Picture, tolerance: u8) -> Result<Comparison, String> {
    if (a.width, a.height) != (b.width, b.height) {
        return Err(format!("The pictures differ in size: {}x{} and {}x{}.", a.width, a.height, b.width, b.height));
    }
    let mut ok = 0usize;
    let mut max_diff = 0u8;
    for (p, q) in a.rgb.chunks(3).zip(b.rgb.chunks(3)) {
        let d = p.iter().zip(q).map(|(x, y)| x.abs_diff(*y)).max().unwrap_or(0);
        max_diff = max_diff.max(d);
        if d <= tolerance {
            ok += 1;
        }
    }
    Ok(Comparison { within: ok as f64 / (a.width * a.height).max(1) as f64, max_diff })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_and_ppm_round_trip_and_compare() {
        let dir = std::env::temp_dir().join(format!("arsandbox-tc-picture-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = Picture { width: 2, height: 1, rgb: vec![10, 20, 30, 200, 100, 0] };
        p.write_png(&dir.join("a.png")).unwrap();
        assert_eq!(Picture::read(&dir.join("a.png")).unwrap(), p);
        std::fs::write(dir.join("a.ppm"), [b"P6\n2 1\n255\n".as_slice(), &[10, 20, 33, 200, 100, 0]].concat()).unwrap();
        let q = Picture::read(&dir.join("a.ppm")).unwrap();
        assert_eq!(compare(&p, &q, 2).unwrap(), Comparison { within: 0.5, max_diff: 3 });
        assert_eq!(compare(&p, &q, 3).unwrap().within, 1.0);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
