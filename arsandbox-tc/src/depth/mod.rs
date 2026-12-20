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

/// Raw depth value meaning "no reading" (Kinect v1, 11 bits).
pub const INVALID_DEPTH: u16 = 2047;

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
    /// Only a degree above 0 is a real correction (`DepthCorrection::isValid`).
    pub fn is_valid(&self) -> bool {
        self.degree > 0
    }

    /// The correction evaluated at every pixel centre (`DepthCorrection::getPixelCorrection(frameSize)`).
    pub fn per_pixel(&self, width: usize, height: usize) -> Vec<PixelCorrection> {
        let deg = self.degree as usize;
        let row = self.segments[0] as usize + deg;
        let mut out = Vec::with_capacity(width * height);
        for y in 0..height {
            let dy = ((y as f32 + 0.5) * self.segments[1] as f32) / height as f32;
            for x in 0..width {
                let dx = ((x as f32 + 0.5) * self.segments[0] as f32) / width as f32;
                out.push(self.bspline(row, dx, dy));
            }
        }
        out
    }

    fn bspline(&self, row: usize, x: f32, y: f32) -> PixelCorrection {
        let deg = self.degree as usize;
        let i0 = y.floor() as usize;
        let j0 = x.floor() as usize;
        let mut t = vec![vec![PixelCorrection::IDENTITY; deg + 1]; deg + 1];
        for i in 0..=deg {
            for j in 0..=deg {
                t[i][j] = self.control_points[(i0 + i) * row + (j0 + j)];
            }
        }
        for ni in 0..deg {
            let sd = deg - ni;
            for j in 0..sd {
                let w0 = ((j0 + j + 1) as f32 - x) / sd as f32;
                let w1 = 1.0 - w0;
                for ti in t.iter_mut().take(sd + 1) {
                    ti[j].scale = w1 * ti[j + 1].scale + w0 * ti[j].scale;
                    ti[j].offset = w1 * ti[j + 1].offset + w0 * ti[j].offset;
                }
            }
            for i in 0..sd {
                let w0 = ((i0 + i + 1) as f32 - y) / sd as f32;
                let w1 = 1.0 - w0;
                for j in 0..=sd {
                    t[i][j].scale = w1 * t[i + 1][j].scale + w0 * t[i][j].scale;
                    t[i][j].offset = w1 * t[i + 1][j].offset + w0 * t[i][j].offset;
                }
            }
        }
        t[0][0]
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
    /// One line for the screen and the log: what this source is.
    fn describe(&self) -> String;
    /// Starts streaming; `sink` is called on the source's thread with each new frame.
    fn start(&mut self, sink: Box<dyn FnMut(RawFrame) + Send>);
    fn stop(&mut self);
}
