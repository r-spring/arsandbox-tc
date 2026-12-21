// AR Sandbox TC: depth frames, camera intrinsics and the depth-source interface (part 1, camera).
// Copyright (C) 2026 the AR Sandbox TC authors. Ported in part from Kreylos's Kinect package
// (Kinect/FrameSource.cpp, kinect-5.1-fe8d8e0, GPL 2 or later).
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

pub mod file;
pub mod kinect;
pub mod lens;
pub mod synth;

use crate::boxlayout::BoxLayout;
use crate::geom::Mat4;

/// Raw depth value meaning "no reading" in Kinect v1 frames and `.depth` streams (11 bits). Shared code does not
/// test for it: it asks the source for its valid range (`DepthSource::valid_depth`).
pub const INVALID_DEPTH: u16 = 2047;

/// "No reading" inside the set-up's mathematics, whatever the sensor: no sensor reports 65535 as a depth.
pub const NO_READING: u16 = u16::MAX;

/// Sets every value outside a source's valid range to `NO_READING`.
pub fn mark_no_reading(data: &mut [u16], (lo, hi): (u16, u16)) {
    for d in data.iter_mut() {
        if *d < lo || *d > hi {
            *d = NO_READING;
        }
    }
}

/// One raw depth frame: row 0 first, values in the camera's raw units.
#[derive(Clone, Debug)]
pub struct RawFrame {
    pub width: usize,
    pub height: usize,
    /// Seconds, in the source's own time base.
    pub time: f64,
    pub data: Vec<u16>,
}

/// Kreylos's lens distortion parameter vector: centre (2), radial k1..k6, tangential p1, p2.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LensDistortion(pub [f64; 10]);

impl LensDistortion {
    pub fn is_identity(&self) -> bool {
        self.0[2..].iter().all(|v| *v == 0.0)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Intrinsics {
    /// Depth-image space `(x + 0.5, y + 0.5, raw depth, 1)` to camera space, row-major.
    pub depth_projection: Mat4,
    pub depth_lens_distortion: LensDistortion,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PixelCorrection {
    pub scale: f32,
    pub offset: f32,
}

impl PixelCorrection {
    pub const IDENTITY: PixelCorrection = PixelCorrection { scale: 1.0, offset: 0.0 };
    pub fn correct(&self, depth: f32) -> f32 {
        depth * self.scale + self.offset
    }
}

/// Per-pixel depth correction as a bivariate B-spline (`FrameSource::DepthCorrection`).
#[derive(Clone, Debug)]
pub struct DepthCorrection {
    pub degree: u32,
    pub segments: [u32; 2],
    pub control_points: Vec<PixelCorrection>,
}

impl DepthCorrection {
    /// A degree above 0 is a real correction (`DepthCorrection::isValid`). Also refused, as files can be damaged:
    /// a degree above the C++ program's 15 and an empty grid, which `per_pixel` cannot evaluate.
    pub fn is_valid(&self) -> bool {
        if !(1..=15).contains(&self.degree) || self.segments.contains(&0) {
            return false;
        }
        let deg = self.degree as usize;
        let needed = (self.segments[0] as usize)
            .checked_add(deg)
            .and_then(|cols| (self.segments[1] as usize).checked_add(deg).and_then(|rows| cols.checked_mul(rows)));
        needed.is_some_and(|n| self.control_points.len() >= n)
    }

    /// The correction evaluated at every pixel centre (`DepthCorrection::getPixelCorrection(frameSize)`).
    pub fn per_pixel(&self, width: usize, height: usize) -> Vec<PixelCorrection> {
        let n = width.checked_mul(height).expect("depth correction size overflow");
        if !self.is_valid() || n == 0 {
            return vec![PixelCorrection::IDENTITY; n];
        }
        let deg = self.degree as usize;
        let row = self.segments[0] as usize + deg;
        let mut out = Vec::with_capacity(n);
        let mut t = [PixelCorrection::IDENTITY; 16 * 16];
        for y in 0..height {
            let dy = ((y as f32 + 0.5) * self.segments[1] as f32) / height as f32;
            for x in 0..width {
                let dx = ((x as f32 + 0.5) * self.segments[0] as f32) / width as f32;
                out.push(self.bspline(row, dx, dy, &mut t));
            }
        }
        out
    }

    fn bspline(&self, row: usize, x: f32, y: f32, t: &mut [PixelCorrection; 16 * 16]) -> PixelCorrection {
        let deg = self.degree as usize;
        let stride = deg + 1;
        let i0 = (y.floor().max(0.0) as usize).min(self.segments[1] as usize - 1);
        let j0 = (x.floor().max(0.0) as usize).min(self.segments[0] as usize - 1);
        for i in 0..=deg {
            let src = (i0 + i) * row + j0;
            t[i * stride..i * stride + stride].copy_from_slice(&self.control_points[src..src + stride]);
        }
        for ni in 0..deg {
            let sd = deg - ni;
            for j in 0..sd {
                let w0 = ((j0 + j + 1) as f32 - x) / sd as f32;
                let w1 = 1.0 - w0;
                for i in 0..=sd {
                    let idx = i * stride + j;
                    t[idx].scale = w1 * t[idx + 1].scale + w0 * t[idx].scale;
                    t[idx].offset = w1 * t[idx + 1].offset + w0 * t[idx].offset;
                }
            }
            for i in 0..sd {
                let w0 = ((i0 + i + 1) as f32 - y) / sd as f32;
                let w1 = 1.0 - w0;
                for j in 0..=sd {
                    let idx = i * stride + j;
                    t[idx].scale = w1 * t[idx + stride].scale + w0 * t[idx].scale;
                    t[idx].offset = w1 * t[idx + stride].offset + w0 * t[idx].offset;
                }
            }
        }
        t[0]
    }
}

/// What every depth source gives the rest of the program. Frames arrive on the source's own thread.
pub trait DepthSource: Send {
    fn size(&self) -> (usize, usize);
    fn intrinsics(&self) -> Intrinsics;
    /// Per-pixel depth correction, if the source has a valid one.
    fn pixel_correction(&self) -> Option<Vec<PixelCorrection>> {
        None
    }
    /// A source that brings its own box layout (the synthetic one) returns it here.
    fn box_layout(&self) -> Option<BoxLayout> {
        None
    }
    /// The raw values that are readings; anything else means "no reading" (Kinect v1: 0 to 2046).
    fn valid_depth(&self) -> (u16, u16) {
        (0, INVALID_DEPTH - 1)
    }
    /// One line for the screen and the log: what this source is.
    fn describe(&self) -> String;
    /// Starts streaming; `sink` is called on the source's thread with each new frame.
    fn start(&mut self, sink: Box<dyn FnMut(RawFrame) + Send>);
    fn stop(&mut self);
}

/// The kinds of depth source, as `--source` and the `source` setting name them: `<kind>` or `<kind>:<argument>`.
/// The flag asks for the camera's own smoothing (the projector set-up turns it off). A new sensor is a module
/// that implements `DepthSource`, plus one line here; see docs/guide/adding-a-sensor.md.
pub type Opener = fn(&str, bool) -> Result<Box<dyn DepthSource>, String>;
pub const KINDS: &[(&str, &str, Opener)] = &[
    ("kinect", "kinect[:<number from 0>], a Kinect v1 (Xbox 360 Kinect)", |arg, smooth| {
        let index = if arg.is_empty() { 0 } else { arg.parse().map_err(|_| format!("kinect:{arg} is not a camera number."))? };
        Ok(Box::new(kinect::KinectSource::open(index, smooth).map_err(|e| e.to_string())?))
    }),
    ("synthetic", "synthetic:<scene>, a built-in landscape (no camera)", |arg, _| {
        Ok(Box::new(synth::SyntheticSource::new(if arg.is_empty() { synth::DEFAULT_SCENE } else { arg })?))
    }),
    ("file", "file:<prefix>, a recording (<prefix>.depth)", |arg, _| {
        Ok(Box::new(file::FileSource::open(arg).map_err(|e| format!("Cannot play the recording: {e}"))?))
    }),
];

/// Opens the depth source a `--source` value names.
pub fn open(spec: &str, smooth: bool) -> Result<Box<dyn DepthSource>, String> {
    let (kind, arg) = spec.split_once(':').unwrap_or((spec, ""));
    let names: Vec<&str> = KINDS.iter().map(|k| k.1).collect();
    let (_, _, open) = KINDS
        .iter()
        .find(|k| k.0.eq_ignore_ascii_case(kind))
        .ok_or_else(|| format!("There is no depth source called {kind}. Choose one of: {}.", names.join("; ")))?;
    open(arg, smooth)
}

#[cfg(test)]
mod registry_tests {
    use super::{DepthCorrection, PixelCorrection};

    #[test]
    fn depth_correction_follows_its_grid() {
        // Degree 1 is linear between control points: point (row i, column j) = (scale j, offset i) gives each pixel
        // its position on the grid, so swapped column and row counts show.
        let (deg, segments) = (1u32, [3u32, 2u32]);
        let control_points = (0..segments[1] + deg)
            .flat_map(|i| (0..segments[0] + deg).map(move |j| PixelCorrection { scale: j as f32, offset: i as f32 }))
            .collect();
        let c = DepthCorrection { degree: deg, segments, control_points };
        assert!(c.is_valid());
        let p = c.per_pixel(6, 4);
        for (y, x) in [(0, 0), (1, 4), (3, 5)] {
            let want = ((x as f32 + 0.5) * 3.0 / 6.0, (y as f32 + 0.5) * 2.0 / 4.0);
            let got = p[y * 6 + x];
            assert!((got.scale - want.0).abs() < 1e-6 && (got.offset - want.1).abs() < 1e-6, "{x},{y}: {got:?}");
        }
        for (degree, segments) in [(0, [3, 2]), (16, [3, 2]), (1, [0, 2])] {
            assert!(!DepthCorrection { degree, segments, control_points: vec![] }.is_valid(), "{degree} {segments:?}");
        }
    }

    #[test]
    fn open_names_the_choices_for_an_unknown_kind() {
        let e = super::open("lidar:x", true).err().unwrap();
        assert!(e.contains("lidar") && e.contains("synthetic:<scene>"), "{e}");
        assert!(super::open("synthetic:no-such-scene", true).is_err());
        let s = super::open("synthetic", true).unwrap();
        assert_eq!(s.valid_depth(), (0, 2046));
    }
}
