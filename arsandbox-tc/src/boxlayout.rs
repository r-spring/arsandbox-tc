// AR Sandbox TC: the box layout file, BoxLayout.txt (part 2, depth pipeline).
// Copyright (C) 2026 the AR Sandbox TC authors. Reads the format of the AR Sandbox (Sandbox.cpp, Oliver Kreylos,
// GPL 2 or later).
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use crate::geom::{parse_numbers, Plane, Vec3};
use std::io;
use std::path::Path;

/// The base plane `(nx, ny, nz), offset` and the box corners lower-left, lower-right, upper-left, upper-right, in
/// camera space.
#[derive(Clone, Debug, PartialEq)]
pub struct BoxLayout {
    pub base_plane: Plane,
    pub corners: [Vec3; 4],
}

impl BoxLayout {
    /// Reads the file as the sandbox does: the plane is normalized and the corners are projected onto it.
    pub fn read(path: &Path) -> io::Result<BoxLayout> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| io::Error::new(e.kind(), format!("cannot read the box layout {}: {e}", path.display())))?;
        Self::parse(&text).map_err(|msg| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {msg}", path.display())))
    }

    pub fn parse(text: &str) -> Result<BoxLayout, String> {
        let mut lines = text.lines().filter(|l| !l.trim().is_empty());
        let mut next = |what: &str, n: usize| -> Result<Vec<f64>, String> {
            let line = lines.next().ok_or(format!("the {what} is missing"))?;
            let v = parse_numbers(line);
            if v.len() != n {
                return Err(format!("the {what} needs {n} numbers: {line}"));
            }
            Ok(v)
        };
        let p = next("base plane", 4)?;
        let mut base_plane = Plane { normal: [p[0], p[1], p[2]], offset: p[3] };
        if !base_plane.offset.is_finite() || base_plane.normal.iter().any(|c| !c.is_finite()) {
            return Err("the base plane contains a non-finite number".into());
        }
        if crate::geom::mag(base_plane.normal) == 0.0 {
            return Err("the base plane's normal is zero".into());
        }
        base_plane.normalize();
        let mut corners = [[0.0; 3]; 4];
        for (i, c) in corners.iter_mut().enumerate() {
            let v = next(&format!("corner {}", i + 1), 3)?;
            if v.iter().any(|x| !x.is_finite()) {
                return Err(format!("corner {} contains a non-finite number", i + 1));
            }
            *c = base_plane.project([v[0], v[1], v[2]]);
        }
        Ok(BoxLayout { base_plane, corners })
    }

    /// BoxLayout.txt exactly as the Python tool writes it: the normal with nine decimals, plain decimals only, and
    /// no comment lines (the sandbox's reader throws on '#').
    pub fn to_text(&self) -> String {
        use std::fmt::Write;
        let n = self.base_plane.normal;
        let mut s = String::with_capacity(192);
        let _ = writeln!(s, "({:.9}, {:.9}, {:.9}), {:.6}", n[0], n[1], n[2], self.base_plane.offset);
        for c in &self.corners {
            let _ = writeln!(s, "({:.6}, {:.6}, {:.6})", c[0], c[1], c[2]);
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_synthetic_layout() {
        let b = BoxLayout::parse(
            "(0.0, 0.0, 1.0), -100.0000\n(-50.8000, -38.1000, -100.0000)\n(50.8000, -38.1000, -100.0000)\n(-50.8000, 38.1000, -100.0000)\n(50.8000, 38.1000, -100.0000)\n",
        )
        .unwrap();
        assert_eq!(b.base_plane.offset, -100.0);
        assert_eq!(b.corners[3], [50.8, 38.1, -100.0]);
    }

    #[test]
    fn projects_corners_and_round_trips() {
        let b = BoxLayout::parse("(0, 0, 2), -200\n(0,0,-90)\n(1,0,-100)\n(0,1,-100)\n(1,1,-100)").unwrap();
        assert_eq!(b.base_plane.offset, -100.0);
        assert_eq!(b.corners[0], [0.0, 0.0, -100.0]);
        assert_eq!(BoxLayout::parse(&b.to_text()).unwrap(), b);
    }

    #[test]
    fn says_what_is_missing() {
        assert!(BoxLayout::parse("(0,0,1), -100\n(0,0,-100)").unwrap_err().contains("corner 2"));
        assert!(BoxLayout::parse("(0,0,inf), -100\n(0,0,-100)\n(1,0,-100)\n(0,1,-100)\n(1,1,-100)").is_err());
    }
}
