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
        let mut bytes = Vec::with_capacity(self.width.saturating_mul(self.height).max(4096));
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
        if bytes.starts_with(b"P6") && bytes.get(2).is_some_and(|b| b.is_ascii_whitespace() || *b == b'#') {
            let mut fields = [0usize; 3];
            let mut nfields = 0;
            let mut i = 2;
            while nfields < 3 {
                loop {
                    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                        i += 1;
                    }
                    if bytes.get(i) == Some(&b'#') {
                        while i < bytes.len() && bytes[i] != b'\n' {
                            i += 1;
                        }
                    } else {
                        break;
                    }
                }
                let start = i;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                let n: usize = std::str::from_utf8(&bytes[start..i]).ok().and_then(|s| s.parse().ok()).ok_or_else(|| bad("PPM header"))?;
                fields[nfields] = n;
                nfields += 1;
            }
            if !bytes.get(i).is_some_and(u8::is_ascii_whitespace) {
                return Err(bad("PPM header"));
            }
            let (w, h) = (fields[0], fields[1]);
            if fields[2] != 255 {
                return Err(bad("PPM not 8-bit"));
            }
            let start = i.checked_add(1).ok_or_else(|| bad("PPM too short"))?;
            let len = w.checked_mul(h).and_then(|px| px.checked_mul(3)).ok_or_else(|| bad("too large"))?;
            let end = start.checked_add(len).ok_or_else(|| bad("PPM too short"))?;
            let data = bytes.get(start..end).ok_or_else(|| bad("PPM too short"))?;
            return Ok(Picture { width: w, height: h, rgb: data.to_vec() });
        }
        let mut dec = png::Decoder::new(std::io::Cursor::new(bytes));
        dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut r = dec.read_info().map_err(|e| bad(&e.to_string()))?;
        let mut buf = vec![0; r.output_buffer_size().ok_or_else(|| bad("too large"))?];
        let info = r.next_frame(&mut buf).map_err(|e| bad(&e.to_string()))?;
        let (w, h) = (info.width as usize, info.height as usize);
        let pixels = w.checked_mul(h).ok_or_else(|| bad("too large"))?;
        let rgb_len = pixels.checked_mul(3).ok_or_else(|| bad("too large"))?;
        let rgb = match info.color_type {
            png::ColorType::Rgb => {
                if buf.len() < rgb_len {
                    return Err(bad("PNG too short"));
                }
                buf.truncate(rgb_len);
                buf
            }
            png::ColorType::Rgba => {
                let rgba_len = pixels.checked_mul(4).ok_or_else(|| bad("too large"))?;
                if buf.len() < rgba_len {
                    return Err(bad("PNG too short"));
                }
                for i in 0..pixels {
                    let s = i * 4;
                    let d = i * 3;
                    buf[d] = buf[s];
                    buf[d + 1] = buf[s + 1];
                    buf[d + 2] = buf[s + 2];
                }
                buf.truncate(rgb_len);
                buf
            }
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
    for (p, q) in a.rgb.chunks_exact(3).zip(b.rgb.chunks_exact(3)) {
        let d = p[0].abs_diff(q[0]).max(p[1].abs_diff(q[1])).max(p[2].abs_diff(q[2]));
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
        // PPM comments and overflow guard
        let ppm_comment = dir.join("c.ppm");
        std::fs::write(&ppm_comment, [b"P6\n# header comment\n2 1\n# max\n255\n".as_slice(), &[1, 2, 3, 4, 5, 6]].concat()).unwrap();
        assert_eq!(Picture::read(&ppm_comment).unwrap(), Picture { width: 2, height: 1, rgb: vec![1, 2, 3, 4, 5, 6] });
        let ppm_overflow = dir.join("bad.ppm");
        std::fs::write(&ppm_overflow, b"P6\n18446744073709551615 2\n255\n").unwrap();
        assert!(Picture::read(&ppm_overflow).is_err());
        // RGBA PNG in-place compaction
        let rgba_path = dir.join("rgba.png");
        let mut rgba_bytes = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut rgba_bytes, 2, 1);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().unwrap().write_image_data(&[10, 20, 30, 255, 200, 100, 0, 128]).unwrap();
        }
        std::fs::write(&rgba_path, rgba_bytes).unwrap();
        assert_eq!(Picture::read(&rgba_path).unwrap(), p);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
