// AR Sandbox TC: the projector set-up's disc finder and background removal (part 5, set-up).
// Copyright (C) 2026 the AR Sandbox TC authors. Port of Kinect/DiskExtractor.cpp and of the background capture in
// Kinect/DirectFrameSource.cpp from Kreylos's Kinect package (kinect-5.1-fe8d8e0, GPL 2 or later), with the settings
// CalibrateProjector.cpp of the AR Sandbox (Oliver Kreylos, GPL 2 or later) gives them.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use crate::boxlayout::BoxLayout;
use crate::depth::lens::{resample, undistorted_lookup};
use crate::depth::{Intrinsics, PixelCorrection, NO_READING};
use crate::geom::{add, cross, dot, mag, sub, transform_point, Mat4, Vec3};
use nalgebra::Matrix3;

/// Frames of the scene without the disc recorded as background (`CalibrateProjector.cpp:157`).
pub const NUM_BACKGROUND_FRAMES: u32 = 120;
/// A pixel this many raw units in front of the background still counts as background (`setBackgroundRemovalFuzz(1)`).
const BACKGROUND_FUZZ: u32 = 1;
/// The disc radius of Kreylos's procedure, in camera-space units (cm).
pub const DISK_RADIUS: f64 = 6.0;
// The rest of the disc finder's settings as CalibrateProjector.cpp:368-372 sets them.
const MAX_BLOB_MERGE_DIST: u16 = 2;
const MIN_NUM_PIXELS: u32 = 250;
const DISK_RADIUS_MARGIN: f64 = 1.10;
const DISK_FLATNESS: f64 = 1.0;

/// The scene without the disc: per pixel, the nearest depth seen in `NUM_BACKGROUND_FRAMES` frames.
pub struct Background {
    width: usize,
    height: usize,
    depth: Vec<u16>,
    frames_left: u32,
}

impl Background {
    /// Starts a new capture (`DirectFrameSource::captureBackground` with `replace`).
    pub fn new(width: usize, height: usize) -> Background {
        Background { width, height, depth: vec![NO_READING; width * height], frames_left: NUM_BACKGROUND_FRAMES }
    }

    /// Takes every raw frame (`DirectFrameSource::processDepthFrameBackground`). While capturing, the frame goes into
    /// the background and stays as it is. Once the capture is complete, every pixel at or behind the background is
    /// set to `NO_READING`, so only what is nearer than the sand is left. Returns whether the capture is complete.
    pub fn process(&mut self, frame: &mut [u16]) -> bool {
        assert_eq!(frame.len(), self.depth.len());
        if self.frames_left > 0 {
            for (b, d) in self.depth.iter_mut().zip(frame.iter()) {
                *b = (*b).min(*d);
            }
            self.frames_left -= 1;
            if self.frames_left > 0 {
                return false;
            }
            self.open();
        }
        for (d, b) in frame.iter_mut().zip(&self.depth) {
            if *d as u32 + BACKGROUND_FUZZ >= *b as u32 {
                *d = NO_READING;
            }
        }
        true
    }

    /// Each pixel takes the nearest depth of its 3 by 3 neighbourhood, so steep sand that flickers does not show
    /// through as foreground.
    fn open(&mut self) {
        let (w, h) = (self.width, self.height);
        let src = self.depth.clone();
        for y in 0..h {
            for x in 0..w {
                let mut m = u16::MAX;
                for yy in y.saturating_sub(1)..(y + 2).min(h) {
                    for xx in x.saturating_sub(1)..(x + 2).min(w) {
                        m = m.min(src[yy * w + xx]);
                    }
                }
                self.depth[y * w + x] = m;
            }
        }
    }
}

/// A disc found in a depth frame (`DiskExtractor::Disk`), in camera space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Disk {
    pub center: Vec3,
    /// Unit normal of the disc's plane, turned away from the camera (z <= 0).
    pub normal: Vec3,
    pub radius: f64,
    pub num_pixels: u32,
}

/// Weighted sums over one blob's pixels in depth-image space `(x + 0.5, y + 0.5, depth)`.
#[derive(Default)]
struct Blob {
    num_pixels: u32,
    weights: f64,
    p: [f64; 3],
    pp: [[f64; 3]; 3],
}

pub struct DiskFinder {
    width: usize,
    height: usize,
    depth_projection: Mat4,
    correction: Vec<PixelCorrection>,
    layout: BoxLayout,
    /// For a camera with lens distortion: frames are resampled to a pinhole picture first (`undistorted_lookup`).
    lookup: Option<Vec<usize>>,
    /// The radius of the disc looked for, in camera-space units (cm).
    pub disk_radius: f64,
}

impl DiskFinder {
    /// `correction` holds one entry per pixel, or is empty for none. Discs outside `layout`'s corners are ignored.
    pub fn new(
        width: usize,
        height: usize,
        intrinsics: &Intrinsics,
        correction: Vec<PixelCorrection>,
        layout: &BoxLayout,
    ) -> Result<DiskFinder, String> {
        // DiskExtractor undistorts each blob's pixels instead; resampling the frame keeps the fit below unchanged.
        let lookup = undistorted_lookup(intrinsics, width, height);
        let correction = match &lookup {
            _ if correction.len() != width * height => Vec::new(),
            Some(table) => resample(table, &correction, PixelCorrection { scale: 1.0, offset: 0.0 }),
            None => correction,
        };
        Ok(DiskFinder {
            width,
            height,
            depth_projection: intrinsics.depth_projection,
            correction,
            layout: layout.clone(),
            lookup,
            disk_radius: DISK_RADIUS,
        })
    }

    /// The discs in a raw frame whose background was removed (`DiskExtractor::processFrame`): patches of
    /// 4-connected pixels at most `MAX_BLOB_MERGE_DIST` apart in depth, fitted as discs in camera space.
    pub fn find(&self, depth: &[u16]) -> Vec<Disk> {
        let (w, h) = (self.width, self.height);
        assert_eq!(depth.len(), w * h);
        let resampled;
        let depth = match &self.lookup {
            Some(table) => {
                resampled = resample(table, depth, NO_READING);
                &resampled[..]
            }
            None => depth,
        };
        let mut seen = vec![false; depth.len()];
        let mut stack = Vec::new();
        let mut disks = Vec::new();
        for start in 0..depth.len() {
            if seen[start] || depth[start] >= NO_READING {
                continue;
            }
            seen[start] = true;
            stack.push(start);
            let mut blob = Blob::default();
            while let Some(i) = stack.pop() {
                self.add_pixel(&mut blob, i, depth[i]);
                let (x, y) = (i % w, i / w);
                let next =
                    [(x > 0, i.wrapping_sub(1)), (x + 1 < w, i + 1), (y > 0, i.wrapping_sub(w)), (y + 1 < h, i + w)];
                for (_, j) in next.into_iter().filter(|n| n.0) {
                    if !seen[j] && depth[j] < NO_READING && depth[i].abs_diff(depth[j]) <= MAX_BLOB_MERGE_DIST {
                        seen[j] = true;
                        stack.push(j);
                    }
                }
            }
            if blob.num_pixels >= MIN_NUM_PIXELS {
                disks.extend(self.fit(&blob).filter(|d| inside_corners(&self.layout, d.center)));
            }
        }
        disks
    }

    fn add_pixel(&self, blob: &mut Blob, i: usize, raw: u16) {
        let z = if self.correction.is_empty() { raw as f64 } else { self.correction[i].correct(raw as f32) as f64 };
        let p = [(i % self.width) as f64 + 0.5, (i / self.width) as f64 + 0.5, z];
        // DiskExtractor weights each pixel by its camera-space z to the fourth.
        let m = &self.depth_projection;
        let cz = (m[2][0] * p[0] + m[2][1] * p[1] + m[2][2] * p[2] + m[2][3])
            / (m[3][0] * p[0] + m[3][1] * p[1] + m[3][2] * p[2] + m[3][3]);
        let weight = (cz * cz) * (cz * cz);
        for r in 0..3 {
            for c in 0..3 {
                blob.pp[r][c] += p[r] * p[c] * weight;
            }
            blob.p[r] += p[r] * weight;
        }
        blob.weights += weight;
        blob.num_pixels += 1;
    }

    /// Principal axes of the blob, measured in camera space: two give the disc's radius, the third its thickness.
    fn fit(&self, b: &Blob) -> Option<Disk> {
        let centroid = b.p.map(|s| s / b.weights);
        let cov = Matrix3::from_fn(|r, c| (b.pp[r][c] - b.p[r] * b.p[c] / b.weights) / b.weights);
        // nalgebra instead of Kreylos's closed-form cubic: a round disc has two equal eigenvalues, where that cubic
        // can take its one-root branch or return the same eigenvector twice.
        let eig = cov.symmetric_eigen();
        let mut order = [0, 1, 2];
        order.sort_by(|&i, &j| eig.eigenvalues[j].abs().total_cmp(&eig.eigenvalues[i].abs()));
        let t = |p: Vec3| transform_point(&self.depth_projection, p);
        let axes: [Vec3; 3] = order.map(|i| {
            let s = eig.eigenvalues[i].abs().sqrt();
            let a: Vec3 = std::array::from_fn(|r| eig.eigenvectors[(r, i)] * s);
            sub(t(add(centroid, a)), t(sub(centroid, a)))
        });
        let len = axes.map(mag);
        let (r_min, r_max) = (self.disk_radius / DISK_RADIUS_MARGIN, self.disk_radius * DISK_RADIUS_MARGIN);
        let round = (r_min..=r_max).contains(&len[0]) && (r_min..=r_max).contains(&len[1]);
        if !(round && len[2] <= DISK_FLATNESS) {
            return None;
        }
        let n = cross(axes[0], axes[1]);
        let n_len = if n[2] > 0.0 { -mag(n) } else { mag(n) };
        Some(Disk {
            center: t(centroid),
            normal: n.map(|v| v / n_len),
            radius: (len[0] * len[1]).sqrt(),
            num_pixels: b.num_pixels,
        })
    }
}

/// Whether `p` lies inside the box's four corners (`CalibrateProjector.cpp:440-443`, kept there under `#if 0`).
fn inside_corners(layout: &BoxLayout, p: Vec3) -> bool {
    let (n, c) = (layout.base_plane.normal, &layout.corners);
    let side = [(0, 1), (1, 3), (3, 2), (2, 0)].map(|(a, b)| dot(cross(n, sub(c[b], c[a])), sub(p, c[a])));
    // Either winding: layouts from Kreylos's hand procedure have corners typed in by a person.
    side.iter().all(|s| *s >= 0.0) || side.iter().all(|s| *s <= 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::{dist, Plane};

    const W: usize = 512;
    const H: usize = 424;

    /// The synthetic streams' depth projection (maui.depth): orthographic, raw depth = 10 * distance from the
    /// camera in cm, the camera 100 cm above the base plane z = -100.
    fn intrinsics() -> Intrinsics {
        Intrinsics {
            depth_projection: [
                [0.198825831703, 0.0, 0.0, -50.8994129159],
                [0.0, 0.198955613577, 0.0, -42.1785900783],
                [0.0, 0.0, -0.1, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
            depth_lens_distortion: Default::default(),
        }
    }

    fn layout(hx: f64, hy: f64) -> BoxLayout {
        let plane = Plane { normal: [0.0, 0.0, 1.0], offset: -100.0 };
        let corners = [[-hx, -hy, -100.0], [hx, -hy, -100.0], [-hx, hy, -100.0], [hx, hy, -100.0]];
        BoxLayout { base_plane: plane, corners }
    }

    /// Flat sand (raw 1000) with 6 cm discs held 20 cm above it (raw 800) at the given camera-space x, y.
    fn scene(discs: &[[f64; 2]]) -> Vec<u16> {
        let m = intrinsics().depth_projection;
        (0..W * H)
            .map(|i| {
                let p = transform_point(&m, [(i % W) as f64 + 0.5, (i / W) as f64 + 0.5, 1000.0]);
                if discs.iter().any(|d| (p[0] - d[0]).hypot(p[1] - d[1]) <= 6.0) { 800 } else { 1000 }
            })
            .collect()
    }

    /// A frame of `discs`, its sand removed by a background of empty frames.
    fn frame(discs: &[[f64; 2]]) -> Vec<u16> {
        let mut bg = Background::new(W, H);
        let sand = scene(&[]);
        while !bg.process(&mut sand.clone()) {}
        let mut f = scene(discs);
        bg.process(&mut f);
        f
    }

    fn finder(layout: &BoxLayout) -> DiskFinder {
        DiskFinder::new(W, H, &intrinsics(), Vec::new(), layout).unwrap()
    }

    #[test]
    fn finds_a_disc_held_over_the_sand() {
        let f = frame(&[[12.3, -7.7]]);
        let d = finder(&layout(50.8, 38.1)).find(&f);
        assert_eq!(d.len(), 1);
        assert!(dist(d[0].center, [12.3, -7.7, -80.0]) < 0.5, "{:?}", d[0]);
        assert!((d[0].radius - 6.0).abs() < 0.3, "{:?}", d[0]);
        assert!((d[0].normal[2] + 1.0).abs() < 1e-9, "{:?}", d[0]);
        assert!(d[0].num_pixels > 2500, "{:?}", d[0]);

        // Corners in the other winding, and a depth correction moving everything 10 cm nearer.
        let mut mirrored = layout(50.8, 38.1);
        mirrored.corners.swap(0, 1);
        mirrored.corners.swap(2, 3);
        let corr = vec![PixelCorrection { scale: 1.0, offset: -100.0 }; W * H];
        let d = DiskFinder::new(W, H, &intrinsics(), corr, &mirrored).unwrap().find(&f);
        assert_eq!(d.len(), 1);
        assert!(dist(d[0].center, [12.3, -7.7, -70.0]) < 0.5, "{:?}", d[0]);

        // A disc of another size is not the disc.
        let mut small = finder(&layout(50.8, 38.1));
        small.disk_radius = 4.0;
        assert!(small.find(&f).is_empty());
    }

    #[test]
    fn ignores_a_disc_outside_the_corners() {
        let f = frame(&[[-10.0, 5.0], [40.0, 0.0]]);
        assert_eq!(finder(&layout(50.8, 38.1)).find(&f).len(), 2);
        let d = finder(&layout(30.0, 25.0)).find(&f);
        assert_eq!(d.len(), 1);
        assert!(dist(d[0].center, [-10.0, 5.0, -80.0]) < 0.5, "{:?}", d[0]);
    }

    #[test]
    fn a_patch_over_the_whole_frame_is_no_disc() {
        assert!(finder(&layout(50.8, 38.1)).find(&vec![800; W * H]).is_empty());
    }

    #[test]
    fn lens_distortion_is_taken_out_first() {
        // A pinhole camera, f = 365 px, raw 800 at 80 cm (distance = 64000 / raw), its lens pulling pixels inwards.
        let f = 365.0;
        let mut i = Intrinsics {
            depth_projection: [
                [1.0 / f, 0.0, 0.0, -256.0 / f],
                [0.0, 1.0 / f, 0.0, -212.0 / f],
                [0.0, 0.0, 0.0, -1.0],
                [0.0, 0.0, 1.0 / 64000.0, 0.0],
            ],
            depth_lens_distortion: Default::default(),
        };
        i.depth_lens_distortion.0[2] = -0.1;
        let plane = Plane { normal: [0.0, 0.0, 1.0], offset: -100.0 };
        let wide = BoxLayout { base_plane: plane, corners: [[-1e3, -1e3, -100.0], [1e3, -1e3, -100.0], [-1e3, 1e3, -100.0], [1e3, 1e3, -100.0]] };
        // What the lens shows: each camera pixel sees the pinhole picture where undistorting it lands.
        let pinhole = |q: [f64; 2]| ((q[0] - 100.5).hypot(q[1] - 80.5) <= 40.0).then_some(800).unwrap_or(NO_READING);
        let g = crate::depth::lens::grid_positions(&i, W, H);
        let frame: Vec<u16> = (0..W * H).map(|k| pinhole([g[2 * k] as f64, g[2 * k + 1] as f64])).collect();
        let mut finder = DiskFinder::new(W, H, &i, Vec::new(), &wide).unwrap();
        finder.disk_radius = 40.0 * 80.0 / f; // 40 px at 80 cm
        let d = finder.find(&frame);
        assert_eq!(d.len(), 1, "{d:?}");
        let c = transform_point(&i.depth_projection, [100.5, 80.5, 800.0]);
        assert!(dist(d[0].center, c) < 0.3, "{:?} vs {c:?}", d[0]);
    }

    #[test]
    fn background_keeps_only_what_is_nearer() {
        let mut bg = Background::new(4, 3);
        let mut first = vec![1000; 12];
        first[5] = 990;
        let copy = first.clone();
        assert!(!bg.process(&mut first));
        assert_eq!(first, copy);
        for i in 1..NUM_BACKGROUND_FRAMES {
            assert_eq!(bg.process(&mut vec![1000; 12]), i == NUM_BACKGROUND_FRAMES - 1);
        }
        // 990 spread over columns 0 to 2; a pixel must be more than 1 unit nearer than the background to stay.
        let mut f = vec![1000; 12];
        (f[0], f[1], f[3], f[7], f[11]) = (989, 988, 998, 999, NO_READING);
        assert!(bg.process(&mut f));
        let kept: Vec<usize> = (0..12).filter(|&i| f[i] != NO_READING).collect();
        assert_eq!(kept, [1, 3]);
    }
}
