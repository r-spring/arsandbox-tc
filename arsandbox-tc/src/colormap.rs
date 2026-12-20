// AR Sandbox TC: elevation colour maps (.cpt files) as 256-entry colour tables.
// Copyright (C) 2026 the AR Sandbox TC authors. Based on ElevationColorMap.cpp of the AR Sandbox by Oliver
// Kreylos and on Vrui's GLColorMap.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use crate::geom::Plane;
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

impl ColorMap {
    /// Reads a colour map. `.cpt` lines are `key r g b` with 0-255 colours; other files are `key, r g b` with 0-1.
    pub fn parse(text: &str, cpt: bool) -> Result<ColorMap, String> {
        let mut keys = Vec::new();
        let mut colors = Vec::new();
        for (n, line) in text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty()) {
            let err = || format!("line {} is not a colour map entry", n + 1);
            let line = if cpt { line.to_string() } else { line.split_once(',').map(|(k, rest)| format!("{k} {rest}")).ok_or_else(err)? };
            let v: Vec<f64> = line.split_whitespace().map(vrui_number).collect::<Option<_>>().ok_or_else(err)?;
            if v.len() != 4 {
                return Err(err());
            }
            keys.push(v[0]);
            let s = if cpt { 255.0 } else { 1.0 };
            colors.push([(v[1] / s) as f32, (v[2] / s) as f32, (v[3] / s) as f32, 1.0]);
        }
        if keys.is_empty() {
            return Err("the colour map has no entries".into());
        }
        if keys.windows(2).any(|k| k[1] < k[0]) {
            return Err("the colour map keys do not go up".into());
        }
        Ok(Self::from_keys(&keys, &colors))
    }

    pub fn load(path: &Path) -> Result<ColorMap, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("Cannot read the colour map {}: {e}", path.display()))?;
        let cpt = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("cpt"));
        Self::parse(&text, cpt).map_err(|e| format!("The colour map {} cannot be used: {e}.", path.display()))
    }

    /// Vrui's `GLColorMap::setColors`: piecewise-linear colours sampled at 256 even steps.
    fn from_keys(keys: &[f64], colors: &[[f32; 4]]) -> ColorMap {
        let (min, max) = (keys[0], keys[keys.len() - 1]);
        let n = keys.len();
        let entries = (0..NUM_ENTRIES)
            .map(|i| {
                let val = i as f64 * (max - min) / (NUM_ENTRIES - 1) as f64 + min;
                let (mut l, mut r) = (0, n);
                while r - l > 1 {
                    let m = (l + r) >> 1;
                    if keys[m] <= val {
                        l = m;
                    } else {
                        r = m;
                    }
                }
                // Past the last key there is nothing to blend with (Vrui reads past its array here; the weight is 0).
                if r < n {
                    let w = ((val - keys[l]) / (keys[r] - keys[l])) as f32;
                    std::array::from_fn(|j| colors[l][j] * (1.0 - w) + colors[r][j] * w)
                } else {
                    colors[n - 1]
                }
            })
            .collect();
        ColorMap { min, max, entries }
    }

    /// The colour range scaled with the box (`scaleFactor`), as the C++ program does after loading.
    pub fn scaled(mut self, sf: f64) -> ColorMap {
        self.min *= sf;
        self.max *= sf;
        self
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
