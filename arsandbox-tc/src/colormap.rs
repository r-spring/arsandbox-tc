// AR Sandbox TC: elevation colour maps (.cpt files) as 256-entry colour tables.
// Copyright (C) 2026 the AR Sandbox TC authors. Based on ElevationColorMap.cpp of the AR Sandbox by Oliver
// Kreylos and on Vrui's GLColorMap.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use crate::geom::Plane;
use std::borrow::Cow;
use std::path::Path;

pub const NUM_ENTRIES: usize = 256;

/// A colour map: 256 RGBA colours spread evenly over the elevation range `min..max`.
#[derive(Clone, Debug, PartialEq)]
pub struct ColorMap {
    pub min: f64,
    pub max: f64,
    pub entries: Vec<[f32; 4]>,
}

/// Vrui's number reader, kept because its rounding decides the last bit of keys like 23.67.
fn vrui_number(s: &str) -> Option<f64> {
    let b = s.as_bytes();
    let mut i = 0;
    let negate = b.first() == Some(&b'-');
    if matches!(b.first(), Some(b'-' | b'+')) {
        i += 1;
    }
    let mut have_digit = false;
    let mut result = 0.0f64;
    while i < b.len() && b[i].is_ascii_digit() {
        have_digit = true;
        result = result * 10.0 + f64::from(b[i] - b'0');
        i += 1;
    }
    if i < b.len() && b[i] == b'.' {
        i += 1;
        let (mut fraction, mut base) = (0.0f64, 1.0f64);
        while i < b.len() && b[i].is_ascii_digit() {
            have_digit = true;
            fraction = fraction * 10.0 + f64::from(b[i] - b'0');
            base *= 10.0;
            i += 1;
        }
        result += fraction / base;
    }
    if !have_digit {
        return None;
    }
    if negate {
        result = -result;
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        i += 1;
        let neg_exp = b.get(i) == Some(&b'-');
        if matches!(b.get(i), Some(b'-' | b'+')) {
            i += 1;
        }
        if !b.get(i).is_some_and(u8::is_ascii_digit) {
            return None;
        }
        let mut e = 0.0f64;
        while i < b.len() && b[i].is_ascii_digit() {
            e = e * 10.0 + f64::from(b[i] - b'0');
            i += 1;
        }
        result *= 10f64.powf(if neg_exp { -e } else { e });
    }
    (i == b.len()).then_some(result)
}

/// One colour map entry: a height and its colour, red, green and blue from 0 to 1.
pub type Stop = (f64, [f32; 3]);

/// The entries of a colour map, as `ColorMap::parse` reads them.
pub fn parse_stops(text: &str, cpt: bool) -> Result<Vec<Stop>, String> {
    let mut stops = Vec::new();
    // Windows editors may start a UTF-8 file with a byte order mark.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    for (n, line) in text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty()) {
        let err = || format!("line {} is not a colour map entry", n + 1);
        let line: Cow<'_, str> = if cpt {
            Cow::Borrowed(line)
        } else {
            Cow::Owned(line.split_once(',').map(|(k, rest)| format!("{k} {rest}")).ok_or_else(err)?)
        };
        let mut it = line.split_whitespace();
        let v = [
            vrui_number(it.next().ok_or_else(err)?).ok_or_else(err)?,
            vrui_number(it.next().ok_or_else(err)?).ok_or_else(err)?,
            vrui_number(it.next().ok_or_else(err)?).ok_or_else(err)?,
            vrui_number(it.next().ok_or_else(err)?).ok_or_else(err)?,
        ];
        if it.next().is_some() {
            return Err(err());
        }
        let s = if cpt { 255.0 } else { 1.0 };
        stops.push((v[0], [(v[1] / s) as f32, (v[2] / s) as f32, (v[3] / s) as f32]));
    }
    Ok(stops)
}

pub fn load_stops(path: &Path) -> Result<Vec<Stop>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("Cannot read the colour map {}: {e}", path.display()))?;
    let cpt = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("cpt"));
    parse_stops(&text, cpt).map_err(|e| format!("The colour map {} cannot be used: {e}.", path.display()))
}

/// The stops as a `.cpt` file, which the C++ program reads too. Colours are rounded to whole 0-255 steps.
pub fn cpt_text(stops: &[Stop]) -> String {
    stops.iter().map(|(h, c)| format!("{h} {} {} {}\n", (c[0] * 255.0).round(), (c[1] * 255.0).round(), (c[2] * 255.0).round())).collect()
}

impl ColorMap {
    /// Reads a colour map. `.cpt` lines are `key r g b` with 0-255 colours; other files are `key, r g b` with 0-1.
    pub fn parse(text: &str, cpt: bool) -> Result<ColorMap, String> {
        Self::from_stops(&parse_stops(text, cpt)?)
    }

    pub fn load(path: &Path) -> Result<ColorMap, String> {
        Self::from_stops(&load_stops(path)?).map_err(|e| format!("The colour map {} cannot be used: {e}.", path.display()))
    }

    /// The map of the given stops: heights going up, each with its colour (0 to 1).
    pub fn from_stops(stops: &[Stop]) -> Result<ColorMap, String> {
        if stops.is_empty() {
            return Err("the colour map has no entries".into());
        }
        if stops.windows(2).any(|s| !(s[1].0 >= s[0].0)) {
            return Err("the colour map keys do not go up".into());
        }
        // The colours are spread from the first height to the last: with no distance between them, every one is NaN.
        if !(stops[stops.len() - 1].0 > stops[0].0) {
            return Err("the colour map needs two different heights".into());
        }
        Ok(Self::from_keys(stops))
    }

    /// Vrui's `GLColorMap::setColors`: piecewise-linear colours sampled at 256 even steps.
    fn from_keys(stops: &[Stop]) -> ColorMap {
        let (min, max) = (stops[0].0, stops[stops.len() - 1].0);
        let n = stops.len();
        let entries = (0..NUM_ENTRIES)
            .map(|i| {
                let val = i as f64 * (max - min) / (NUM_ENTRIES - 1) as f64 + min;
                let (mut l, mut r) = (0, n);
                while r - l > 1 {
                    let m = (l + r) >> 1;
                    if stops[m].0 <= val {
                        l = m;
                    } else {
                        r = m;
                    }
                }
                // Past the last key there is nothing to blend with (Vrui reads past its array here; the weight is 0).
                if r < n {
                    let w = ((val - stops[l].0) / (stops[r].0 - stops[l].0)) as f32;
                    let (cl, cr) = (stops[l].1, stops[r].1);
                    [cl[0] * (1.0 - w) + cr[0] * w, cl[1] * (1.0 - w) + cr[1] * w, cl[2] * (1.0 - w) + cr[2] * w, 1.0]
                } else {
                    let cl = stops[n - 1].1;
                    [cl[0], cl[1], cl[2], 1.0]
                }
            })
            .collect();
        ColorMap { min, max, entries }
    }

    /// The plane equation that turns a camera-space point into a texture coordinate of this map.
    pub fn texture_plane(&self, plane: &Plane) -> [f32; 4] {
        let n = NUM_ENTRIES as f64;
        let hms = (n - 1.0) / ((self.max - self.min) * n);
        let hmo = 0.5 / n - hms * self.min;
        [(plane.normal[0] * hms) as f32, (plane.normal[1] * hms) as f32, (plane.normal[2] * hms) as f32, (-plane.offset * hms + hmo) as f32]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vrui_number_reads_like_vrui() {
        assert_eq!(vrui_number("-0.02"), Some(-(2.0 / 100.0)));
        assert_eq!(vrui_number("23.67"), Some(23.0 + 67.0 / 100.0));
        assert_eq!(vrui_number("1e2"), Some(100.0));
        assert_eq!(vrui_number("x"), None);
        assert_eq!(vrui_number("."), None);
    }

    #[test]
    fn two_keys_blend_evenly() {
        let m = ColorMap::parse("0 0 0 0\n255 255 0 0\n", true).unwrap();
        assert_eq!(m.entries.len(), 256);
        assert_eq!(m.entries[0], [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(m.entries[255], [1.0, 0.0, 0.0, 1.0]);
        assert!((m.entries[128][0] - 128.0 / 255.0).abs() < 1e-6);
        let other = ColorMap::parse("0, 0 0 0\n1, 1 0 0\n", false).unwrap();
        assert_eq!(other.entries[255], [1.0, 0.0, 0.0, 1.0]);
        assert!(ColorMap::parse("0 0 0\n", true).is_err());
        assert!(ColorMap::parse("1 0 0 0\n0 0 0 0\n", true).is_err());
        // One height, once or twice: nothing to spread the colours over.
        assert!(ColorMap::parse("5 0 0 0\n", true).is_err());
        assert!(ColorMap::parse("5 0 0 0\n5 255 0 0\n", true).is_err());
        assert!(ColorMap::from_stops(&[(f64::NAN, [0.0; 3]), (1.0, [1.0; 3])]).is_err());
        assert!(ColorMap::from_stops(&[(0.0, [0.0; 3]), (f64::NAN, [1.0; 3])]).is_err());
        assert!(ColorMap::parse("\u{feff}0 0 0 0\n1 255 0 0\n", true).is_ok());
    }

    #[test]
    fn written_stops_read_back() {
        let stops = vec![(-12.5, [0.0, 0.2, 1.0]), (0.0, [1.0, 1.0, 1.0]), (30.0, [0.5, 0.0, 0.0])];
        let back = parse_stops(&cpt_text(&stops), true).unwrap();
        assert_eq!(back.len(), 3);
        for (a, b) in stops.iter().zip(&back) {
            assert_eq!(a.0, b.0);
            assert!(a.1.iter().zip(&b.1).all(|(x, y)| (x - y).abs() <= 0.5 / 255.0 + 1e-6), "{a:?} {b:?}");
        }
    }

    #[test]
    fn shipped_maps_load() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("share/etc");
        let mut n = 0;
        for e in std::fs::read_dir(&dir).unwrap() {
            let p = e.unwrap().path();
            if p.extension().is_some_and(|x| x == "cpt") {
                ColorMap::load(&p).unwrap();
                n += 1;
            }
        }
        assert!(n >= 1, "no colour maps in {}", dir.display());
    }
}
