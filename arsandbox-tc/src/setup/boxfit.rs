// AR Sandbox TC: the box set-up's mathematics, without its screen (part 5, set-up, step 2: the box).
// Copyright (C) 2026 the AR Sandbox TC authors. Port of the mathematics of bin/arsandbox-calibrate and of the
// averaging in CaptureDepth.cpp, from the fork https://github.com/r-spring/arsandbox (GPL 2 or later), kept
// arithmetic for arithmetic so its numbers match the Python tool's.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use crate::boxlayout::BoxLayout;
use crate::depth::lens::{resample, undistorted_lookup};
use crate::depth::{Intrinsics, PixelCorrection, RawFrame, NO_READING};
use crate::geom::{cross, sub, transform, Mat4, Plane, Vec3};
use crate::{dump, log};
use std::cmp::Ordering;
use std::collections::{HashMap, VecDeque};
use std::io;
use std::path::{Path, PathBuf};

/// The sea slider, in cm below the flat sand. The default follows the repo's `etc/BoxLayout.txt`, 3.97 cm under
/// the sand measured on calibration day; a negative value puts the flat sand under water.
pub const SEA_DEFAULT_CM: i32 = 4;
pub const SEA_MIN_CM: i32 = -5;
pub const SEA_MAX_CM: i32 = 15;
const WALL_MARGIN: f64 = 0.10; // share of each side kept clear of the walls when fitting the sand
const OUTLIER_CM: f64 = 1.0;
const REGION_CM: f64 = 2.0; // first placement: how far from the rough plane still counts as flat sand
const NOT_FLAT_CM: f64 = 1.5; // shortcut: a guess for an averaged Kinect v1 picture; tune with the real camera
const SIDES_CM: f64 = 3.0;
const SQUARE_DEG: f64 = 5.0;
const MIN_POINTS: usize = 200;
const MAX_POINTS: f64 = 20000.0;
const LOOKS_ALONG: &str = "The camera looks along the sand.";

/// A dot on the picture: image position `(ux, uy)`; pixel `(x, y)` covers `[x, x+1) x [y, y+1)`, row 0 at the bottom.
pub type Dot = [f64; 2];

/// One averaged picture of the sand: what a CaptureDepth file holds.
#[derive(Clone, Debug)]
pub struct Capture {
    pub width: usize,
    pub height: usize,
    /// The number of frames averaged, as the file gives it ("?" when it does not).
    pub frames: String,
    pub serial: String,
    /// The picture still has the camera's lens distortion in it (a capture file can say so); `average_frames`
    /// takes it out.
    pub distortion: bool,
    /// `Intrinsics::depth_projection`: `(x + 0.5, y + 0.5, depth, 1)` to camera space, in cm.
    pub projection: Mat4,
    /// The depth-corrected mean raw depth of each pixel, row 0 first; NaN where missing.
    pub depth: Vec<f32>,
}

/// The sand's plane and how well it fits: `kept` is the share of the sample within 1 cm of it, `spread` the
/// distance from it (cm) that 95% of the sample is within.
#[derive(Clone, Debug, PartialEq)]
pub struct Fit {
    pub plane: Plane,
    pub rms: f64,
    pub kept: f64,
    pub spread: f64,
}

/// One line of what the set-up says under the picture; a warning is shown in red.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub text: String,
    pub warning: bool,
}

/// CaptureDepth for a live source: each pixel's valid raw values averaged over the frames, the depth correction
/// applied to the mean, NaN where the pixel was valid in fewer than half of the frames. Frames of another size are
/// skipped, as CaptureDepth's callback skips them. A camera with lens distortion gets its picture resampled to a
/// pinhole one, which the box maths below assumes.
pub fn average_frames(
    frames: &[RawFrame],
    (width, height): (usize, usize),
    correction: Option<&[PixelCorrection]>,
    intrinsics: &Intrinsics,
    serial: &str,
) -> Capture {
    let n = width * height;
    let correction = correction.filter(|c| c.len() == n);
    let (mut sums, mut counts, mut used) = (vec![0.0f64; n], vec![0u32; n], 0u32);
    for frame in frames.iter().filter(|f| f.width == width && f.height == height) {
        for ((s, c), &d) in sums.iter_mut().zip(counts.iter_mut()).zip(&frame.data) {
            if d != NO_READING {
                *s += f64::from(d);
                *c += 1;
            }
        }
        used += 1;
    }
    let depth: Vec<f32> = (0..n)
        .map(|i| {
            if counts[i] * 2 < used {
                return f32::NAN;
            }
            let mean = (sums[i] / f64::from(counts[i])) as f32;
            correction.map_or(mean, |c| c[i].correct(mean))
        })
        .collect();
    let depth = match undistorted_lookup(intrinsics, width, height) {
        Some(table) => resample(&table, &depth, f32::NAN),
        None => depth,
    };
    Capture {
        width,
        height,
        frames: used.to_string(),
        serial: serial.to_string(),
        distortion: false,
        projection: intrinsics.depth_projection,
        depth,
    }
}

/// Reads a capture file written by CaptureDepth (header described there); any fault in its contents gives the
/// tool's one plain sentence.
pub fn read_capture(path: &Path) -> io::Result<Capture> {
    let data = std::fs::read(path)
        .map_err(|e| io::Error::new(e.kind(), format!("cannot read the picture {}: {e}", path.display())))?;
    let bad = || io::Error::new(io::ErrorKind::InvalidData, "The camera's picture could not be read.");
    let mut head: HashMap<String, Vec<String>> = HashMap::new();
    let mut pos = 0;
    loop {
        let end = match data[pos..].iter().position(|b| *b == b'\n') {
            Some(e) if head.len() <= 30 => pos + e,
            _ => return Err(bad()),
        };
        let line = String::from_utf8_lossy(&data[pos..end]).replace(',', " ");
        let words: Vec<String> = line.split_whitespace().map(String::from).collect();
        pos = end + 1;
        if words == ["end"] {
            break;
        }
        if let Some((key, rest)) = words.split_first() {
            head.insert(key.clone(), rest.to_vec());
        }
    }
    let joined = |key: &str, default: &str| head.get(key).map_or(default.to_string(), |w| w.join(" "));
    let parsed = || -> Option<Capture> {
        let size: Vec<usize> = head.get("size")?.iter().map(|v| v.parse().ok()).collect::<Option<_>>()?;
        let m: Vec<f64> = head.get("projection")?.iter().map(|v| v.parse().ok()).collect::<Option<_>>()?;
        let distortion = head.get("distortion")?.first()? != "0";
        let &[width, height] = size.as_slice() else { return None };
        let bytes = width.checked_mul(height)?.checked_mul(4)?;
        if head.get("ARSANDBOX-DEPTH")? != &["1"]
            || width == 0
            || height == 0
            || m.len() != 16
            || !m.iter().all(|v| v.is_finite())
            || data.len() - pos != bytes
        {
            return None;
        }
        Some(Capture {
            width,
            height,
            frames: joined("frames", "?"),
            serial: joined("serial", "unknown"),
            distortion,
            projection: [0, 1, 2, 3].map(|r| [m[4 * r], m[4 * r + 1], m[4 * r + 2], m[4 * r + 3]]),
            depth: data[pos..].chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect(),
        })
    };
    parsed().ok_or_else(bad)
}

impl Capture {
    /// The tool refuses a picture with lens distortion still in it: its ray formula leaves the distortion out.
    /// `Err` holds the dialog's title and text; trying again does not help.
    pub fn usable(&self) -> Result<(), [&'static str; 2]> {
        if self.distortion {
            return Err([
                "This picture cannot be used to set up the box.",
                "It was saved with the camera's lens distortion still in it. Take the picture again here.",
            ]);
        }
        Ok(())
    }
}

/// Python's `sum()` of floats, which compensates (Neumaier) since Python 3.12: summed alike, the numbers repeat
/// the Python tool's.
fn psum(values: impl IntoIterator<Item = f64>) -> f64 {
    let (mut s, mut c) = (0.0f64, 0.0f64);
    for x in values {
        let t = s + x;
        c += if s.abs() >= x.abs() { (s - t) + x } else { (x - t) + s };
        s = t;
    }
    if c != 0.0 && c.is_finite() {
        s + c
    } else {
        s
    }
}

fn dot(a: Vec3, b: Vec3) -> f64 {
    psum((0..3).map(|i| a[i] * b[i]))
}

fn norm(a: Vec3) -> f64 {
    dot(a, a).sqrt()
}

/// The camera-space point of image position `(ux, uy)` with depth value `d`; None where w is 0.
fn unproject(m: &Mat4, ux: f64, uy: f64, d: f64) -> Option<Vec3> {
    let p = transform(m, [ux, uy, d, 1.0]);
    (p[3] != 0.0).then(|| [p[0] / p[3], p[1] / p[3], p[2] / p[3]])
}

/// The plane with a unit normal pointing at the camera (offset < 0).
fn normalise_plane(n: Vec3, offset: f64) -> Plane {
    let length = if offset > 0.0 { -norm(n) } else { norm(n) };
    Plane { normal: n.map(|v| v / length), offset: offset / length }
}

/// Least-squares plane through the points (perpendicular distances), or None.
fn fit_plane(points: &[Vec3]) -> Option<Plane> {
    if points.len() < 3 {
        return None;
    }
    let k = points.len() as f64;
    let c = [0, 1, 2].map(|i| psum(points.iter().map(|p| p[i])) / k);
    let (mut xx, mut xy, mut xz, mut yy, mut yz, mut zz) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    for p in points {
        let (x, y, z) = (p[0] - c[0], p[1] - c[1], p[2] - c[2]);
        xx += x * x;
        xy += x * y;
        xz += x * z;
        yy += y * y;
        yz += y * z;
        zz += z * z;
    }
    // The normal is the scatter matrix's eigenvector with the smallest eigenvalue, which is the dominant one of its
    // adjugate (exactly so when the points lie on a plane), hence power iteration.
    let a = [
        [yy * zz - yz * yz, xz * yz - xy * zz, xy * yz - xz * yy],
        [xz * yz - xy * zz, xx * zz - xz * xz, xy * xz - xx * yz],
        [xy * yz - xz * yy, xy * xz - xx * yz, xx * yy - xy * xy],
    ];
    let mut v = a[0];
    for row in &a[1..] {
        if dot(*row, *row) > dot(v, v) {
            v = *row;
        }
    }
    for _ in 0..8 {
        let length = norm(v);
        if !(length > 0.0 && length.is_finite()) {
            return None;
        }
        v = a.map(|row| dot(row, v) / length);
    }
    if !(norm(v) > 0.0) {
        return None;
    }
    Some(normalise_plane(v, dot(v, c)))
}

/// The plane in depth-image space, `M^T (n, -offset)`: zero at `(ux, uy, d, 1)` on the plane.
fn depth_plane(m: &Mat4, plane: &Plane) -> [f64; 4] {
    let pi = [plane.normal[0], plane.normal[1], plane.normal[2], -plane.offset];
    [0, 1, 2, 3].map(|c| psum((0..4).map(|r| m[r][c] * pi[r])))
}

/// Where the camera ray through image position `u` meets the plane; needs no depth under `u`.
fn corner_from_handle(m: &Mat4, plane: &Plane, u: Dot) -> Result<Vec3, String> {
    let pd = depth_plane(m, plane);
    if pd[2] == 0.0 {
        return Err(LOOKS_ALONG.into());
    }
    let d = -(pd[0] * u[0] + pd[1] * u[1] + pd[3]) / pd[2];
    // No point, or one at infinity: the ray runs along the sand.
    unproject(m, u[0], u[1], d).filter(|p| p.iter().all(|v| v.is_finite())).ok_or_else(|| LOOKS_ALONG.into())
}

/// The four items in order around their middle, so the outline does not cross itself.
fn ring<T: Copy>(items: [T; 4], xy: impl Fn(&T) -> Dot) -> [T; 4] {
    let cx = psum(items.iter().map(|p| xy(p)[0])) / 4.0;
    let cy = psum(items.iter().map(|p| xy(p)[1])) / 4.0;
    let angle = |p: &T| (xy(p)[1] - cy).atan2(xy(p)[0] - cx);
    let mut out = items;
    out.sort_by(|a, b| angle(a).partial_cmp(&angle(b)).unwrap_or(Ordering::Equal));
    out
}

/// The base plane fitted to the sand inside the dots, keeping 10% of each side clear of the walls. Points further
/// than 1 cm from the fit are dropped and the fit repeated. None when the camera sees too little sand there.
pub fn fit_base_plane(cap: &Capture, dots: &[Dot; 4]) -> Option<Fit> {
    fit_inside(cap, dots, WALL_MARGIN)
}

fn fit_inside(cap: &Capture, dots: &[Dot; 4], margin: f64) -> Option<Fit> {
    let (w, h) = (cap.width, cap.height);
    let quad = ring(*dots, |p| *p);
    let cx = psum(quad.iter().map(|p| p[0])) / 4.0;
    let cy = psum(quad.iter().map(|p| p[1])) / 4.0;
    let k = 1.0 - 2.0 * margin;
    let quad = quad.map(|[x, y]| [cx + k * (x - cx), cy + k * (y - cy)]);
    let area = psum((0..4).map(|i| quad[(i + 3) % 4][0] * quad[i][1] - quad[i][0] * quad[(i + 3) % 4][1])).abs() / 2.0;
    // A sample is plenty for 3 numbers, and keeps refits quick.
    let step = (area / MAX_POINTS).sqrt().ceil().max(1.0) as usize;
    let y_lo = quad.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min);
    let y_hi = quad.iter().map(|p| p[1]).fold(f64::NEG_INFINITY, f64::max);
    let mut points = Vec::new();
    for y in ((y_lo as i64).max(0)..(h as i64).min(y_hi as i64 + 1)).step_by(step) {
        let v = y as f64 + 0.5;
        let xs: Vec<f64> = (0..4)
            .map(|i| (quad[i], quad[(i + 1) % 4]))
            .filter(|(a, b)| (a[1] <= v && v < b[1]) || (b[1] <= v && v < a[1]))
            .map(|(a, b)| a[0] + (v - a[1]) * (b[0] - a[0]) / (b[1] - a[1]))
            .collect();
        if xs.len() < 2 {
            continue;
        }
        let x_lo = xs.iter().copied().fold(f64::INFINITY, f64::min);
        let x_hi = xs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let row = y as usize * w;
        for x in (((x_lo - 0.5).ceil() as i64).max(0)..(w as i64 - 1).min((x_hi - 0.5).floor() as i64) + 1).step_by(step) {
            let d = cap.depth[row + x as usize];
            if !d.is_nan() {
                points.extend(unproject(&cap.projection, x as f64 + 0.5, v, d.into()));
            }
        }
    }
    let off = |pl: &Plane, p: &Vec3| pl.normal[0] * p[0] + pl.normal[1] * p[1] + pl.normal[2] * p[2] - pl.offset;
    let enough = |pts: &[Vec3]| if pts.len() >= MIN_POINTS { fit_plane(pts) } else { None };
    let mut plane = enough(&points);
    let mut near = Vec::new();
    for _ in 0..3 {
        // More than one round: wall pixels inside the dots can move the first fit over 1 cm.
        let pl = plane?;
        near = points.iter().copied().filter(|p| off(&pl, p).abs() <= OUTLIER_CM).collect();
        plane = enough(&near);
    }
    let plane = plane?;
    let mut offs: Vec<f64> = points.iter().map(|p| off(&plane, p).abs()).collect();
    offs.sort_by(f64::total_cmp);
    let rms = (psum(near.iter().map(|p| off(&plane, p) * off(&plane, p))) / near.len() as f64).sqrt();
    let spread = offs[(0.95 * (offs.len() - 1) as f64) as usize];
    Some(Fit { plane, rms, kept: near.len() as f64 / points.len() as f64, spread })
}

/// Height of every pixel above the plane in cm, towards the camera; NaN where the camera saw nothing.
fn heights(cap: &Capture, plane: &Plane) -> Vec<f32> {
    let (m, pd) = (&cap.projection, depth_plane(&cap.projection, plane));
    let mut h = cap.depth.clone();
    for y in 0..cap.height {
        let v = y as f64 + 0.5;
        let (a, b, row) = (pd[1] * v + pd[3], m[3][1] * v + m[3][3], y * cap.width);
        for x in 0..cap.width {
            let d = f64::from(cap.depth[row + x]);
            if !d.is_nan() {
                let u = x as f64 + 0.5;
                let w = m[3][0] * u + m[3][2] * d + b;
                h[row + x] = if w != 0.0 { ((pd[0] * u + pd[2] * d + a) / w) as f32 } else { f32::NAN };
            }
        }
    }
    h
}

/// First places for the dots: the four extreme points, along the picture's diagonals, of the flat region connected
/// to the middle (`h`: heights above the rough plane). 15% in from the picture's corners when there is no such
/// region. Order: lower-left, lower-right, upper-left, upper-right.
fn first_dots(cap: &Capture, h: Option<&[f32]>) -> [Dot; 4] {
    let (w, ht) = (cap.width, cap.height);
    let (wf, hf) = (w as f64, ht as f64);
    let fallback = [[0.15 * wf, 0.15 * hf], [0.85 * wf, 0.15 * hf], [0.15 * wf, 0.85 * hf], [0.85 * wf, 0.85 * hf]];
    let Some(h) = h else { return fallback };
    let mut flat: Vec<u8> = h.iter().map(|v| u8::from(f64::from(*v).abs() <= REGION_CM)).collect();
    let seed = (ht / 3..2 * ht / 3)
        .flat_map(|y| (w / 3..2 * w / 3).map(move |x| (x.abs_diff(w / 2) + y.abs_diff(ht / 2), y * w + x)))
        .filter(|&(_, i)| flat[i] == 1)
        .min();
    let Some((_, start)) = seed else { return fallback };
    flat[start] = 2;
    let mut todo = VecDeque::from([start]);
    let mut count = 0usize;
    let (mut lo_s, mut hi_s, mut lo_t, mut hi_t) = (i64::MAX, i64::MIN, i64::MAX, i64::MIN);
    let mut ext = [start; 4]; // lower-left (least x+y), lower-right (most x-y), upper-left, upper-right
    while let Some(i) = todo.pop_front() {
        count += 1;
        let (x, y) = ((i % w) as i64, (i / w) as i64);
        let (s, t) = (x + y, x - y);
        if s < lo_s {
            (lo_s, ext[0]) = (s, i);
        }
        if s > hi_s {
            (hi_s, ext[3]) = (s, i);
        }
        if t > hi_t {
            (hi_t, ext[1]) = (t, i);
        }
        if t < lo_t {
            (lo_t, ext[2]) = (t, i);
        }
        let (i, wi) = (i as i64, w as i64);
        for j in [if x > 0 { i - 1 } else { -1 }, if x < wi - 1 { i + 1 } else { -1 }, i - wi, i + wi] {
            if (0..(w * ht) as i64).contains(&j) && flat[j as usize] == 1 {
                flat[j as usize] = 2;
                todo.push_back(j as usize);
            }
        }
    }
    if (count as f64) < 0.05 * wf * hf {
        return fallback;
    }
    ext.map(|i| [(i % w) as f64 + 0.5, (i / w) as f64 + 0.5])
}

/// What the picture step starts with: the dots' first places, the fit for them, and each pixel's height above the
/// plane of the picture's middle, for shading the picture (None when that middle has too little sand).
pub fn analyse(cap: &Capture) -> ([Dot; 4], Option<Fit>, Option<Vec<f32>>) {
    let (w, h) = (cap.width as f64, cap.height as f64);
    let middle = [[w / 3.0, h / 3.0], [2.0 * w / 3.0, h / 3.0], [w / 3.0, 2.0 * h / 3.0], [2.0 * w / 3.0, 2.0 * h / 3.0]];
    let above = fit_inside(cap, &middle, 0.0).map(|f| heights(cap, &f.plane));
    let dots = first_dots(cap, above.as_deref());
    (dots, fit_base_plane(cap, &dots), above)
}

/// The corners as the sandbox wants them: lower-left, lower-right, upper-left, upper-right as the camera sees them,
/// a quarter turn on when that puts the box's long side first (`n`: the plane's normal, pointing at the camera).
fn order_corners(corners: [Vec3; 4], n: Vec3) -> Result<[Vec3; 4], String> {
    let e1 = sub([1.0, 0.0, 0.0], n.map(|v| n[0] * v)); // the camera's x axis, laid onto the plane
    let length = norm(e1);
    if length == 0.0 {
        return Err(LOOKS_ALONG.into());
    }
    let e1 = e1.map(|v| v / length);
    let e2 = cross(n, e1);
    let c = [0, 1, 2].map(|i| psum(corners.iter().map(|p| p[i])) / 4.0);
    let flat = ring(corners.map(|p| (dot(sub(p, c), e1), dot(sub(p, c), e2), p)), |q| [q.0, q.1]);
    let k = (0..4).min_by(|&a, &b| (flat[a].0 + flat[a].1).partial_cmp(&(flat[b].0 + flat[b].1)).unwrap_or(Ordering::Equal));
    let k = k.unwrap_or(0);
    let [ll, lr, ur, ul] = [0, 1, 2, 3].map(|i| flat[(k + i) % 4].2); // counter-clockwise from the camera
    // The sandbox lays the long side of its picture and of its water grid along corner 0 -> 1. A camera mounted a
    // quarter turn round sees the box's short side there: go one corner on. Only when that side is clearly the
    // shorter one: on a nearly square box a dot moved by a centimetre must not turn the picture a quarter round.
    if norm(sub(lr, ll)) + norm(sub(ur, ul)) < 0.9 * (norm(sub(ul, ll)) + norm(sub(ur, lr))) {
        return Ok([lr, ur, ll, ul]);
    }
    Ok([ll, lr, ul, ur])
}

/// The box layout for the dots on the fitted sand: the corners where the dots' camera rays meet the sand, in the
/// sandbox's order, and the plane lowered by `sea_cm`. `turn` gives the half-turned order (upper-right, upper-left,
/// lower-right, lower-left), which the sandbox also accepts and which turns the projected picture round. `Err`
/// holds what the tool says about a bad shape.
pub fn to_layout(projection: &Mat4, plane: &Plane, dots: &[Dot; 4], sea_cm: i32, turn: bool) -> Result<BoxLayout, String> {
    let plane = normalise_plane(plane.normal, plane.offset);
    let mut seen = [[0.0; 3]; 4];
    for (c, u) in seen.iter_mut().zip(dots) {
        *c = corner_from_handle(projection, &plane, *u)?;
    }
    let mut corners = order_corners(seen, plane.normal)?;
    if turn {
        corners.reverse();
    }
    // The sandbox needs n.((c1-c0)x(c2-c0)) > 0; checked at every corner, so the shape is also convex.
    let around = [corners[0], corners[1], corners[3], corners[2]];
    if (0..4).any(|i| {
        dot(plane.normal, cross(sub(around[(i + 1) % 4], around[i]), sub(around[(i + 3) % 4], around[i]))) <= 0.0
    }) {
        return Err("The dots do not make a box shape. Put one dot on each corner of the sand.".into());
    }
    // The corners stay on the sand, where the person saw them. The sandbox moves them onto the saved (lowered) plane
    // along its normal, which keeps them over the same spot of sand; rays taken down to the lowered plane instead
    // would spread them outwards by the camera's perspective.
    Ok(BoxLayout { base_plane: Plane { normal: plane.normal, offset: plane.offset - f64::from(sea_cm) }, corners })
}

/// The size line shown while the dots move, and the warnings when they do not make a rectangle.
fn box_size(c: &[Vec3; 4]) -> (String, Vec<String>) {
    let (bottom, top) = (norm(sub(c[1], c[0])), norm(sub(c[3], c[2])));
    let (left, right) = (norm(sub(c[2], c[0])), norm(sub(c[3], c[1])));
    let (a, b) = ((bottom + top) / 2.0, (left + right) / 2.0);
    let text = format!("Your box measures about {:.0} x {:.0} cm. Does that match the real box?", a.max(b), a.min(b));
    let mut warnings = Vec::new();
    let sides = (bottom - top).abs().max((left - right).abs());
    if sides > SIDES_CM {
        warnings.push(format!("The dots do not make a rectangle: two opposite sides differ by {sides:.1} cm."));
    }
    let around = [c[0], c[1], c[3], c[2]];
    let mut worst = 0.0f64;
    for i in 0..4 {
        let (u, v) = (sub(around[(i + 1) % 4], around[i]), sub(around[(i + 3) % 4], around[i]));
        let cos = (dot(u, v) / (norm(u) * norm(v))).clamp(-1.0, 1.0);
        worst = worst.max((90.0 - cos.acos().to_degrees()).abs());
    }
    if worst > SQUARE_DEG {
        warnings.push(format!("The dots do not make a rectangle: one corner is {worst:.0} degrees off square."));
    }
    (text, warnings)
}

/// What the set-up says under the picture for these dots and this fit: the box size, the warnings (dots not a
/// rectangle, sand not flat, too little sand seen), and whether the layout may be saved.
pub fn check(projection: &Mat4, fit: Option<&Fit>, dots: &[Dot; 4]) -> (Vec<Line>, bool) {
    let say = |text: String, warning: bool| Line { text, warning };
    let Some(fit) = fit else {
        let text = "The camera cannot see enough flat sand between the dots. Put each dot on a corner of the sand, or \
                    take the picture again.";
        return (vec![say(text.into(), true)], false);
    };
    let mut lines = Vec::new();
    let ok = match to_layout(projection, &fit.plane, dots, SEA_DEFAULT_CM, false) {
        Ok(layout) => {
            let (text, warnings) = box_size(&layout.corners);
            lines.push(say(text, false));
            lines.extend(warnings.into_iter().map(|w| say(w, true)));
            true
        }
        Err(e) => {
            lines.push(say(e, true));
            false
        }
    };
    lines.push(if fit.spread > NOT_FLAT_CM {
        let text = format!(
            "The sand is not flat enough (bumps of about {:.1} cm). Flatten it and take the picture again.",
            fit.spread
        );
        say(text, true)
    } else {
        say(format!("The sand is flat to within {:.1} cm.", fit.spread), false)
    });
    (lines, ok)
}

/// The words beside the sea slider.
pub fn sea_text(cm: i32) -> String {
    match cm {
        1.. => format!("The sea starts {cm} cm below the flat sand."),
        0 => "The sea starts at the flat sand.".into(),
        _ => format!("The flat sand is {} cm under water.", -cm),
    }
}

/// BoxLayout.txt exactly as the Python tool writes it: the normal with nine decimals, plain decimals only, and no
/// comment lines (the sandbox's reader throws on '#').
fn layout_text(layout: &BoxLayout) -> String {
    let (n, offset) = (layout.base_plane.normal, layout.base_plane.offset);
    let mut s = format!("({:.9}, {:.9}, {:.9}), {:.6}\n", n[0], n[1], n[2], offset);
    for c in &layout.corners {
        s.push_str(&format!("({:.6}, {:.6}, {:.6})\n", c[0], c[1], c[2]));
    }
    s
}

/// Saves the layout through a temporary file and a rename. An existing file is first copied to
/// `<path>.bak-<date>-<time>`, so every earlier layout stays. An error unless the file then reads back exactly.
pub fn write_layout(path: &Path, layout: &BoxLayout) -> io::Result<()> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    write_layout_at(path, layout, now)
}

fn write_layout_at(path: &Path, layout: &BoxLayout, now: u64) -> io::Result<()> {
    let context = |what: String| move |e: io::Error| io::Error::new(e.kind(), format!("{what}: {e}"));
    let text = layout_text(layout);
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).map_err(context(format!("cannot create {}", folder.display())))?;
    }
    if path.exists() {
        let mut bak = path.as_os_str().to_owned();
        bak.push(backup_suffix(now));
        let bak = PathBuf::from(bak);
        if !bak.exists() {
            // A second save within the same second: the first copy is the one to keep.
            std::fs::copy(path, &bak).map_err(context(format!("cannot keep the old layout as {}", bak.display())))?;
        }
        log::info(&format!("kept the old layout as {}", bak.display()));
    }
    dump::write_atomic(path, text.as_bytes(), &[])?;
    let back = std::fs::read_to_string(path).map_err(context(format!("cannot read back {}", path.display())))?;
    if back != text {
        return Err(io::Error::other(format!("{} does not read back as written.", path.display())));
    }
    log::info(&format!("saved {}:\n{text}", path.display()));
    Ok(())
}

// shortcut: the date is UTC where the Python tool uses local time (std knows no time zones); use local time once a
// date crate is in the build.
fn backup_suffix(secs: u64) -> String {
    let (days, s) = (secs / 86_400, secs % 86_400);
    // Days since 1970-01-01 to a civil date (Howard Hinnant's civil_from_days).
    let z = days + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = era * 400 + yoe + u64::from(month <= 2);
    format!(".bak-{year:04}{month:02}{day:02}-{:02}{:02}{:02}", s / 3600, s / 60 % 60, s % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::depth::LensDistortion;
    use crate::geom::{invert, transform_point, IDENTITY};
    use std::sync::OnceLock;

    // The tests of the fork's tests/test_calibrate_box.py, ported. Expected numbers and texts come from running the
    // Python tool's own functions on the very inputs built here (scene_is_the_picture_python_saw checks that).

    /// Depth projection of the rig's first-generation Kinect (serial A00366A18104044A), as in the Python tests.
    const KINECT_V1: Mat4 = [
        [0.0001736666634678841, 0.0, 0.0, -0.0555733323097229],
        [0.0, 0.0001736666634678841, 0.0, -0.04167999923229218],
        [0.0, 0.0, 0.0, -0.1],
        [0.0, 0.0, -2.894444391131401e-06, 0.003153230512825151],
    ];
    const W: usize = 640;
    const H: usize = 480;
    // make_scene() of the Python tests: flat sand tilted 3 degrees, 125 cm from the camera, under a box turned 2
    // degrees. Python's numbers, as they come from sin and cos.
    const N: Vec3 = [0.04532426763774015, 0.026167978121471914, 0.9986295347545738];
    const E1: Vec3 = [0.9983637803755109, 0.033700979793521796, -0.04619530274038235];
    const E2: Vec3 = [-0.034863631443403056, 0.9990893257772254, -0.024597689334320706];
    const CENTRE: Vec3 = [2.0, -1.5, -125.22301035170793];
    const SAND: Plane = Plane { normal: N, offset: -125.0 };
    /// The corner lines Python writes for the true dots of the 110 x 82 cm box.
    const SCENE_CORNERS: &str = "(-51.480599, -44.316216, -121.673763)\n(58.339417, -40.609108, -126.755247)\n\
                                 (-54.339417, 37.609108, -123.690774)\n(55.480599, 41.316216, -128.772257)\n";

    fn scene_text(offset: &str) -> String {
        format!("(0.045324268, 0.026167978, 0.998629535), {offset}\n{SCENE_CORNERS}")
    }

    /// The box's corners LL, LR, UL, UR for a box of `size` cm, as make_scene() places them.
    fn corners(size: (f64, f64)) -> [Vec3; 4] {
        let half = (size.0 / 2.0, size.1 / 2.0);
        [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)]
            .map(|(i, j): (f64, f64)| [0, 1, 2].map(|k| CENTRE[k] + i * half.0 * E1[k] + j * half.1 * E2[k]))
    }

    fn pixels(points: [Vec3; 4]) -> [Dot; 4] {
        let minv = invert(&KINECT_V1).unwrap();
        points.map(|p| {
            let q = transform_point(&minv, p);
            [q[0], q[1]]
        })
    }

    fn capture(width: usize, height: usize, projection: Mat4, depth: Vec<f32>) -> Capture {
        let serial = "A00366A18104044A".into();
        Capture { width, height, frames: "60".into(), serial, distortion: false, projection, depth }
    }

    /// A number in [0, 1) from a pixel's index (splitmix64), so that Python can make the same picture.
    fn unit(i: u64) -> f64 {
        let mut z = i.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 11) as f64 / 9_007_199_254_740_992.0
    }

    /// scene_depth() of the Python tests: the sand inside the box, walls 15 cm higher all round, a NaN patch over the
    /// middle, 1% NaN pixels and noise of about 0.5 raw units; the noise comes from `unit`, not Python's random.
    fn scene() -> &'static Capture {
        static SCENE: OnceLock<Capture> = OnceLock::new();
        SCENE.get_or_init(|| {
            let minv = invert(&KINECT_V1).unwrap();
            let mut depth = Vec::with_capacity(W * H);
            for y in 0..H {
                for x in 0..W {
                    let i = (y * W + x) as u64;
                    if ((300..345).contains(&x) && (225..260).contains(&y)) || unit(2 * i) < 0.01 {
                        depth.push(f32::NAN);
                        continue;
                    }
                    let r = transform_point(&KINECT_V1, [x as f64 + 0.5, y as f64 + 0.5, 800.0]);
                    let mut p = r.map(|v| v * -125.0 / dot(N, r));
                    let q = sub(p, CENTRE);
                    if dot(q, E1).abs() > 55.0 || dot(q, E2).abs() > 41.0 {
                        p = r.map(|v| v * (-125.0 + 15.0) / dot(N, r));
                    }
                    depth.push((transform_point(&minv, p)[2] + 1.7 * (unit(2 * i + 1) - 0.5)) as f32);
                }
            }
            capture(W, H, KINECT_V1, depth)
        })
    }

    fn fnv(depth: &[f32]) -> u64 {
        let bytes = depth.iter().flat_map(|v| if v.is_nan() { u32::MAX } else { v.to_bits() }.to_le_bytes());
        bytes.fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
    }

    fn close(a: &[f64], b: &[f64], tol: f64) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() <= tol)
    }

    fn assert_plane_close(plane: &Plane, n: Vec3, offset: f64, cm: f64, deg: f64) {
        let cos = dot(plane.normal, n) / (dot(plane.normal, plane.normal) * dot(n, n)).sqrt();
        assert!(cos.clamp(-1.0, 1.0).acos().to_degrees() < deg, "{plane:?} vs {n:?}");
        assert!((plane.offset - offset).abs() < cm, "{plane:?} vs {offset}");
    }

    /// The Python tool's fit for the same input; only rounding noise is allowed.
    fn assert_python_fit(fit: &Fit, python: [f64; 7]) {
        let n = fit.plane.normal;
        let got = [n[0], n[1], n[2], fit.plane.offset, fit.rms, fit.kept, fit.spread];
        assert!(close(&got, &python, 1e-9), "{got:?} vs Python's {python:?}");
    }

    /// n . ((c1 - c0) x (c2 - c0)) > 0, as the sandbox needs.
    fn upright(l: &BoxLayout) -> bool {
        let c = l.corners;
        dot(l.base_plane.normal, cross(sub(c[1], c[0]), sub(c[2], c[0]))) > 0.0
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tc-boxfit-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn names(folder: &Path) -> Vec<String> {
        let mut v: Vec<String> =
            std::fs::read_dir(folder).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into()).collect();
        v.sort();
        v
    }

    /// A capture file in CaptureDepth's format.
    fn write_capture(path: &Path, cap: &Capture) {
        let m: Vec<String> = cap.projection.iter().flatten().map(|v| format!("{v:?}")).collect();
        let head = format!(
            "ARSANDBOX-DEPTH 1\nsize {} {}\nframes {}\nserial {}\ndistortion {}\nprojection {}\nend\n",
            cap.width,
            cap.height,
            cap.frames,
            cap.serial,
            u8::from(cap.distortion),
            m.join(" ")
        );
        let mut bytes = head.into_bytes();
        bytes.extend(cap.depth.iter().flat_map(|v| v.to_le_bytes()));
        std::fs::write(path, bytes).unwrap();
    }

    #[test]
    fn scene_is_the_picture_python_saw() {
        assert_eq!(fnv(&scene().depth), 0xe0d0_f768_0853_325f);
        assert_eq!(scene().depth.iter().filter(|v| v.is_nan()).count(), 4609);
    }

    #[test]
    fn frames_average_like_capture_depth() {
        let x = NO_READING;
        let frame = |data: Vec<u16>| RawFrame { width: 3, height: 1, time: 0.0, data };
        let frames = [
            frame(vec![1000, 1000, 1000]),
            frame(vec![1001, x, x]),
            RawFrame { width: 2, height: 1, time: 0.0, data: vec![x, x] }, // another size: skipped, not counted
            frame(vec![1002, 1010, x]),
            frame(vec![1003, x, x]),
        ];
        let plain = Intrinsics { depth_projection: IDENTITY, depth_lens_distortion: LensDistortion::default() };
        let cap = average_frames(&frames, (3, 1), None, &plain, "synthetic");
        // Pixel 1 is valid in 2 of the 4 frames, exactly half: kept. Pixel 2, in 1 of 4: missing.
        assert_eq!(cap.depth[..2], [1001.5, 1005.0]);
        assert!(cap.depth[2].is_nan());
        assert_eq!((cap.frames.as_str(), cap.serial.as_str(), cap.distortion), ("4", "synthetic", false));
        assert!(cap.usable().is_ok());
        let correction = [PixelCorrection { scale: 2.0, offset: -1.0 }; 3];
        let cap = average_frames(&frames, (3, 1), Some(&correction), &plain, "v2");
        assert_eq!(cap.depth[..2], [2002.0, 2009.0]); // corrected after averaging, as CaptureDepth does
        // A pinhole camera with lens distortion: the picture comes back undistorted, so the box step can use it.
        let pinhole = [[1.0, 0.0, 0.0, -1.5], [0.0, 1.0, 0.0, -0.5], [0.0, 0.0, 0.0, -1.0], [0.0, 0.0, -0.001, 1.0]];
        let mut lens = Intrinsics { depth_projection: pinhole, depth_lens_distortion: LensDistortion::default() };
        lens.depth_lens_distortion.0[2] = 1.0;
        let cap = average_frames(&frames, (3, 1), None, &lens, "v2");
        assert!(!cap.distortion && cap.usable().is_ok());
        // The middle pixel is on the lens centre and stays; the outer ones are pushed out of the picture.
        assert_eq!(cap.depth[1], 1005.0);
        assert!(cap.depth[0].is_nan() && cap.depth[2].is_nan());
    }

    #[test]
    fn round_trip_on_the_rig_file() {
        // The fork's etc/BoxLayout.txt, read as the sandbox reads it.
        let rig = BoxLayout::parse(
            "(-0.00207023, -0.0117765, 0.999929), -130\n(-63.177, -46.9878, -124.267)\n(62.725, -46.1235, -123.157)\n\
             (-63.7202, 47.0463, -122.722)\n(62.1818, 47.9106, -121.612)\n",
        )
        .unwrap();
        let dots = pixels(rig.corners);
        assert!(dots.iter().all(|&[x, y]| 0.0 < x && x < W as f64 && 0.0 < y && y < H as f64));
        let got = to_layout(&KINECT_V1, &rig.base_plane, &dots, 0, false).unwrap();
        for (c, g) in rig.corners.iter().zip(&got.corners) {
            assert!(close(c, g, 0.01), "{c:?} vs {g:?}");
        }
        assert!(close(&got.base_plane.normal, &rig.base_plane.normal, 1e-9));
        assert!((got.base_plane.offset - rig.base_plane.offset).abs() < 1e-9);
        assert_eq!(
            layout_text(&got),
            "(-0.002070229, -0.011776494, 0.999928512), -129.999937\n(-63.163697, -46.912125, -130.692503)\n\
             (62.740040, -46.037943, -130.421539)\n(-63.705989, 47.127141, -129.586094)\n\
             (62.197748, 48.001322, -129.315130)\n"
        );
    }

    #[test]
    fn capture_file_reads_back() {
        let dir = temp_dir("capture");
        let path = dir.join("scene.capture");
        write_capture(&path, scene());
        let cap = read_capture(&path).unwrap();
        assert_eq!((cap.width, cap.height, cap.serial.as_str(), cap.frames.as_str()), (W, H, "A00366A18104044A", "60"));
        assert_eq!(cap.projection, KINECT_V1);
        assert!(!cap.distortion);
        assert!(cap.depth[245 * W + 320].is_nan());
        assert_eq!(fnv(&cap.depth), fnv(&scene().depth));
        let data = std::fs::read(&path).unwrap();
        let short = dir.join("short.capture");
        std::fs::write(&short, &data[..data.len() - 4]).unwrap();
        assert_eq!(read_capture(&short).unwrap_err().to_string(), "The camera's picture could not be read.");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn picture_saved_with_distortion_is_refused() {
        let dir = temp_dir("v2");
        let path = dir.join("v2.capture");
        let mut cap = capture(4, 4, KINECT_V1, vec![1000.0; 16]);
        cap.distortion = true;
        write_capture(&path, &cap);
        let [title, detail] = read_capture(&path).unwrap().usable().unwrap_err();
        assert_eq!(title, "This picture cannot be used to set up the box.");
        assert!(detail.contains("lens distortion"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn plane_fit_recovers_the_sand() {
        let fit = fit_base_plane(scene(), &pixels(corners((110.0, 82.0)))).unwrap();
        assert_plane_close(&fit.plane, N, -125.0, 0.1, 0.1);
        assert!(fit.spread < 0.6 && fit.kept > 0.99);
        assert_python_fit(
            &fit,
            [
                0.04533428992793319,
                0.02620205079012707,
                0.9986281864092971,
                -125.00182180775623,
                0.22147992936540709,
                1.0,
                0.3653199967285303,
            ],
        );
    }

    #[test]
    fn plane_fit_is_not_pulled_by_the_walls() {
        let dots = pixels(corners((110.0, 82.0)));
        let cx = psum(dots.iter().map(|p| p[0])) / 4.0;
        let cy = psum(dots.iter().map(|p| p[1])) / 4.0;
        // 55 px (about 12 cm) out on the rim: past the 10% margin, so wall pixels get into the sample.
        let out = dots.map(|[x, y]| [x + 55f64.copysign(x - cx), y + 55f64.copysign(y - cy)]);
        let fit = fit_base_plane(scene(), &out).unwrap();
        assert!(fit.kept < 0.98); // walls were in the sample...
        assert_plane_close(&fit.plane, N, -125.0, 0.1, 0.1); // ...and left no mark
        assert_python_fit(
            &fit,
            [
                0.045364137762896724,
                0.02631639796601131,
                0.9986238241716063,
                -124.99902824041236,
                0.22232644583033193,
                0.9675588683720142,
                0.3778841364033525,
            ],
        );
    }

    #[test]
    fn fit_needs_some_sand() {
        let empty = capture(W, H, KINECT_V1, vec![f32::NAN; W * H]);
        assert_eq!(fit_base_plane(&empty, &pixels(corners((110.0, 82.0)))), None);
    }

    #[test]
    fn every_handle_order_saves_the_same_file() {
        let dots = pixels(corners((110.0, 82.0)));
        let orders = (0..256usize).map(|k| [k & 3, k >> 2 & 3, k >> 4 & 3, k >> 6 & 3]);
        let orders: Vec<[usize; 4]> = orders.filter(|p| (1..4).all(|i| !p[..i].contains(&p[i]))).collect();
        assert_eq!(orders.len(), 24);
        for p in orders {
            let layout = to_layout(&KINECT_V1, &SAND, &p.map(|i| dots[i]), SEA_DEFAULT_CM, false).unwrap();
            assert_eq!(layout_text(&layout), scene_text("-129.000000"), "dots in the order {p:?}");
        }
        let mut reversed = dots;
        reversed.reverse();
        let layout = to_layout(&KINECT_V1, &SAND, &reversed, SEA_DEFAULT_CM, false).unwrap();
        assert!(upright(&layout));
        for (got, want) in layout.corners.iter().zip(&corners((110.0, 82.0))) {
            assert!(close(got, want, 0.01)); // lower-left, lower-right, upper-left, upper-right
        }
    }

    #[test]
    fn turn_around_writes_the_half_turned_order() {
        let dots = pixels(corners((110.0, 82.0)));
        let plain = to_layout(&KINECT_V1, &SAND, &dots, SEA_DEFAULT_CM, false).unwrap();
        let turned = to_layout(&KINECT_V1, &SAND, &dots, SEA_DEFAULT_CM, true).unwrap();
        let mut reversed = plain.corners;
        reversed.reverse();
        assert_eq!(turned.corners, reversed); // upper-right, upper-left, lower-right, lower-left
        assert!(upright(&turned));
        let lines: Vec<&str> = SCENE_CORNERS.lines().rev().collect();
        assert_eq!(layout_text(&turned), format!("(0.045324268, 0.026167978, 0.998629535), -129.000000\n{}\n", lines.join("\n")));
    }

    #[test]
    fn camera_a_quarter_turn_round_still_puts_the_long_side_first() {
        let s = corners((82.0, 110.0)); // the camera's x axis runs along the box's short side
        let layout = to_layout(&KINECT_V1, &SAND, &pixels(s), SEA_DEFAULT_CM, false).unwrap();
        let c = layout.corners;
        assert!((norm(sub(c[1], c[0])) - 110.0).abs() < 0.05); // corner 0 -> 1: the long side
        assert!((norm(sub(c[2], c[0])) - 82.0).abs() < 0.05);
        assert!(upright(&layout));
        assert!(c.iter().all(|g| s.iter().any(|w| close(g, w, 0.01)))); // the same four points, one corner on
        assert_eq!(
            layout_text(&layout),
            "(0.045324268, 0.026167978, 0.998629535), -129.000000\n(44.850415, -55.068173, -125.764145)\n\
             (41.015415, 54.831653, -128.469891)\n(-37.015415, -57.831653, -121.976130)\n\
             (-40.850415, 52.068173, -124.681876)\n"
        );
        let turned = to_layout(&KINECT_V1, &SAND, &pixels(s), SEA_DEFAULT_CM, true).unwrap(); // still long side first
        let t = turned.corners;
        assert!((norm(sub(t[1], t[0])) - 110.0).abs() < 0.05);
        assert!(upright(&turned));
        assert_eq!(
            layout_text(&turned),
            "(0.045324268, 0.026167978, 0.998629535), -129.000000\n(-40.850415, 52.068173, -124.681876)\n\
             (-37.015415, -57.831653, -121.976130)\n(41.015415, 54.831653, -128.469891)\n\
             (44.850415, -55.068173, -125.764145)\n"
        );
        let s = corners((98.0, 100.0)); // nearly square: stays as the camera sees it, whatever the dots' centimetres
        let layout = to_layout(&KINECT_V1, &SAND, &pixels(s), SEA_DEFAULT_CM, false).unwrap();
        assert!(layout.corners.iter().zip(&s).all(|(g, w)| close(g, w, 0.01)));
        assert_eq!(
            layout_text(&layout),
            "(0.045324268, 0.026167978, 0.998629535), -129.000000\n(-45.176644, -53.105814, -121.729556)\n\
             (52.663007, -49.803118, -126.256696)\n(-48.663007, 46.803118, -124.189325)\n\
             (49.176644, 50.105814, -128.716465)\n"
        );
    }

    #[test]
    fn normal_ends_up_pointing_at_the_camera() {
        assert_eq!(normalise_plane([0.0, 0.0, -2.0], 250.0), Plane { normal: [0.0, 0.0, 1.0], offset: -125.0 });
        let dots = pixels(corners((110.0, 82.0)));
        let flipped = Plane { normal: N.map(|v| -v), offset: 125.0 };
        assert_eq!(
            to_layout(&KINECT_V1, &flipped, &dots, SEA_DEFAULT_CM, false),
            to_layout(&KINECT_V1, &SAND, &dots, SEA_DEFAULT_CM, false)
        );
        let points: Vec<Vec3> =
            (-5..=5).flat_map(|x| (-5..=5).map(move |y| [x as f64, y as f64, -100.0 + 0.1 * x as f64])).collect();
        let fit = fit_plane(&points).unwrap();
        assert!(fit.normal[2] > 0.0 && fit.offset < 0.0);
    }

    #[test]
    fn dots_that_do_not_make_a_box_are_refused() {
        let [ll, lr, _, ur] = pixels(corners((110.0, 82.0)));
        let dent = [(ll[0] + ur[0]) / 2.0 + 100.0, (ll[1] + ur[1]) / 2.0 - 50.0]; // inside the triangle ll, lr, ur
        assert_eq!(
            to_layout(&KINECT_V1, &SAND, &[ll, lr, dent, ur], SEA_DEFAULT_CM, false),
            Err("The dots do not make a box shape. Put one dot on each corner of the sand.".into())
        );
    }

    #[test]
    fn saved_file_reads_back_as_sandbox_reads_it() {
        let dir = temp_dir("save");
        let folder = dir.join("config").join("arsandbox");
        let path = folder.join("BoxLayout.txt");
        let dots = pixels(corners((110.0, 82.0)));
        write_layout(&path, &to_layout(&KINECT_V1, &SAND, &dots, 3, false).unwrap()).unwrap();
        assert_eq!(names(&folder), ["BoxLayout.txt"]);
        let layout = to_layout(&KINECT_V1, &SAND, &dots, 12, false).unwrap();
        write_layout_at(&path, &layout, 1_797_625_800).unwrap();
        write_layout_at(&path, &layout, 1_797_625_800).unwrap(); // again within the same second: the first copy stays
        let bak = "BoxLayout.txt.bak-20261218-203000"; // dated, so none is lost
        assert_eq!(names(&folder), ["BoxLayout.txt", bak]); // and no temporary file left
        assert_eq!(std::fs::read_to_string(folder.join(bak)).unwrap(), scene_text("-128.000000"));
        let written = std::fs::read_to_string(&path).unwrap();
        assert_eq!(written, scene_text("-137.000000"));
        assert_eq!(written.lines().count(), 5);
        assert!(!written.to_lowercase().contains('e')); // plain decimals, no exponents
        let read = BoxLayout::read(&path).unwrap();
        assert!(close(&read.base_plane.normal, &layout.base_plane.normal, 1e-8));
        assert!((read.base_plane.offset - layout.base_plane.offset).abs() < 1e-5);
        assert!((read.base_plane.offset - (-125.0 - 12.0)).abs() < 1e-5);
        for (c, d) in layout.corners.iter().zip(&read.corners) {
            // The sandbox drops each corner 12 cm along the normal.
            assert!(close(d, &sub(*c, read.base_plane.normal.map(|v| 12.0 * v)), 1e-5), "{c:?} vs {d:?}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn sea_level_moves_only_the_offset() {
        let dots = pixels(corners((110.0, 82.0)));
        let at = |sea| to_layout(&KINECT_V1, &SAND, &dots, sea, false).unwrap();
        let (l0, l12, l4, l5) = (at(0), at(12), at(SEA_DEFAULT_CM), at(SEA_MIN_CM));
        for l in [&l12, &l4, &l5] {
            assert_eq!((l.base_plane.normal, l.corners), (l0.base_plane.normal, l0.corners));
        }
        // Python's offsets for sea 0, 12, the default (the repo file's sea, 3.97 cm under the sand) and -5:
        let python = [-125.00000000000001, -137.0, -129.0, -120.00000000000001];
        let got = [l0.base_plane.offset, l12.base_plane.offset, l4.base_plane.offset, l5.base_plane.offset];
        assert!(close(&got, &python, 1e-9), "{got:?}");
        assert_eq!(SEA_DEFAULT_CM, 4);
        assert_eq!(sea_text(SEA_DEFAULT_CM), "The sea starts 4 cm below the flat sand.");
        assert_eq!(sea_text(0), "The sea starts at the flat sand.");
        assert_eq!(sea_text(SEA_MIN_CM), "The flat sand is 5 cm under water."); // the plane goes up, the corners stay
    }

    #[test]
    fn first_placement_finds_the_corners() {
        let (dots, fit, heights) = analyse(scene());
        assert_eq!(dots, [[76.5, 30.5], [584.5, 55.5], [67.5, 414.5], [567.5, 424.5]]); // Python's
        for (got, want) in dots.iter().zip(&pixels(corners((110.0, 82.0)))) {
            assert!((got[0] - want[0]).hypot(got[1] - want[1]) < 15.0);
        }
        let fit = fit.unwrap();
        assert_plane_close(&fit.plane, N, -125.0, 0.1, 0.1);
        assert_python_fit(
            &fit,
            [
                0.0453013577045123,
                0.026215574625425713,
                0.9986293259449106,
                -125.00385550367228,
                0.22191192900978182,
                1.0,
                0.36507994228250595,
            ],
        );
        assert_eq!(heights.map(|h| h.len()), Some(W * H));
        let layout = to_layout(&KINECT_V1, &fit.plane, &dots, SEA_DEFAULT_CM, false).unwrap();
        assert_eq!(
            layout_text(&layout),
            "(0.045301358, 0.026215575, 0.998629326), -129.003856\n(-51.455435, -44.270693, -121.679055)\n\
             (58.222614, -40.612750, -126.750466)\n(-54.242981, 37.486733, -123.698862)\n\
             (55.348286, 41.259632, -128.769354)\n"
        );
    }

    #[test]
    fn first_placement_falls_back_on_an_empty_picture() {
        let (dots, fit, heights) = analyse(&capture(W, H, KINECT_V1, vec![f32::NAN; W * H]));
        assert_eq!(dots, [[96.0, 72.0], [544.0, 72.0], [96.0, 408.0], [544.0, 408.0]]);
        assert_eq!(fit, None);
        assert_eq!(heights, None); // nothing to shade: the picture stays grey
    }

    #[test]
    fn synthetic_camera_gives_its_own_box() {
        // SynthScene.h, scene "flat": orthographic projection on a 512x424 frame, sand 2 cm above its base plane (raw
        // 980, z = -98) in the middle 512x384 rows; its box corners are the outermost pixel centres of that area.
        let (sx, sy) = (101.6 / 511.0, 76.2 / 383.0);
        let m = [[sx, 0.0, 0.0, -256.0 * sx], [0.0, sy, 0.0, -212.0 * sy], [0.0, 0.0, -0.1, 0.0], [0.0, 0.0, 0.0, 1.0]];
        let depth = (0..424).flat_map(|y| (0..512).map(move |_| if (20..404).contains(&y) { 980.0 } else { f32::NAN }));
        let (dots, fit, _) = analyse(&capture(512, 424, m, depth.collect()));
        assert_eq!(dots, [[0.5, 20.5], [511.5, 20.5], [0.5, 403.5], [511.5, 403.5]]); // Python's
        let fit = fit.unwrap();
        assert_plane_close(&fit.plane, [0.0, 0.0, 1.0], -98.0, 1e-4, 1e-4);
        let layout = to_layout(&m, &fit.plane, &dots, SEA_DEFAULT_CM, false).unwrap();
        assert_plane_close(&layout.base_plane, [0.0, 0.0, 1.0], -102.0, 1e-4, 1e-4);
        let want = [20.0, 403.0].map(|y| [0.0, 511.0].map(|x| [(x + 0.5 - 256.0) * sx, (y + 0.5 - 212.0) * sy, -98.0]));
        assert!(layout.corners.iter().zip(want.as_flattened()).all(|(g, w)| close(g, w, 0.2)));
        assert_eq!(
            layout_text(&layout),
            "(0.000000000, 0.000000000, 1.000000000), -102.000000\n(-50.800000, -38.100000, -98.000000)\n\
             (50.800000, -38.100000, -98.000000)\n(-50.800000, 38.100000, -98.000000)\n\
             (50.800000, 38.100000, -98.000000)\n"
        );
    }

    #[test]
    fn size_text_and_warnings() {
        let (text, warnings) = box_size(&[[0.0, 0.0, -100.0], [100.0, 0.0, -100.0], [0.0, 75.0, -100.0], [100.0, 75.0, -100.0]]);
        assert_eq!(text, "Your box measures about 100 x 75 cm. Does that match the real box?");
        assert!(warnings.is_empty());
        let narrow_top = [[0.0, 0.0, -100.0], [100.0, 0.0, -100.0], [2.5, 75.0, -100.0], [97.5, 75.0, -100.0]];
        let (text, warnings) = box_size(&narrow_top);
        assert!(text.contains("about 98 x 75 cm"));
        assert_eq!(warnings, ["The dots do not make a rectangle: two opposite sides differ by 5.0 cm."]);
        let (s, c) = (8f64.to_radians().sin() * 75.0, 8f64.to_radians().cos() * 75.0);
        let skewed = [[0.0, 0.0, -100.0], [100.0, 0.0, -100.0], [s, c, -100.0], [100.0 + s, c, -100.0]];
        let (_, warnings) = box_size(&skewed);
        assert_eq!(warnings, ["The dots do not make a rectangle: one corner is 8 degrees off square."]);
    }

    #[test]
    fn check_says_what_the_tool_says() {
        // update_status of the Python tool, its texts from the Python run.
        let dots = pixels(corners((110.0, 82.0)));
        let fit = fit_base_plane(scene(), &dots).unwrap();
        let line = |text: &str, warning| Line { text: text.into(), warning };
        let size = "Your box measures about 110 x 82 cm. Does that match the real box?";
        let flat = "The sand is flat to within 0.4 cm.";
        assert_eq!(check(&KINECT_V1, Some(&fit), &dots), (vec![line(size, false), line(flat, false)], true));
        let none = "The camera cannot see enough flat sand between the dots. Put each dot on a corner of the sand, or take \
                    the picture again.";
        assert_eq!(check(&KINECT_V1, None, &dots), (vec![line(none, true)], false));
        let [ll, lr, _, ur] = dots;
        let dent = [(ll[0] + ur[0]) / 2.0 + 100.0, (ll[1] + ur[1]) / 2.0 - 50.0];
        let shape = "The dots do not make a box shape. Put one dot on each corner of the sand.";
        assert_eq!(check(&KINECT_V1, Some(&fit), &[ll, lr, dent, ur]), (vec![line(shape, true), line(flat, false)], false));
        let bumpy = Fit { spread: 2.04, ..fit };
        let bumps = "The sand is not flat enough (bumps of about 2.0 cm). Flatten it and take the picture again.";
        assert_eq!(check(&KINECT_V1, Some(&bumpy), &dots), (vec![line(size, false), line(bumps, true)], true));
    }

    #[test]
    fn backup_names_are_dated() {
        // time.strftime(".bak-%Y%m%d-%H%M%S", time.gmtime(secs)) in Python.
        for (secs, want) in [
            (0, ".bak-19700101-000000"),
            (951_782_400, ".bak-20000229-000000"),
            (1_709_164_800, ".bak-20240229-000000"),
            (1_797_625_800, ".bak-20261218-203000"),
            (1_797_782_399, ".bak-20261220-155959"),
            (4_102_444_799, ".bak-20991231-235959"),
            (4_107_542_400, ".bak-21000301-000000"),
        ] {
            assert_eq!(backup_suffix(secs), want);
        }
    }
}
