// AR Sandbox TC: lens-distortion correction for depth cameras that report one (most sensors after the Kinect v1).
// Copyright (C) 2026 the AR Sandbox TC authors. Port of Video/LensDistortion of Vrui and of
// FrameSource::IntrinsicParameters::updateTransforms of the Kinect package, both by Oliver Kreylos.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use super::{Intrinsics, LensDistortion};

/// Vrui's formula: rational radial part with 3 numerator and 3 denominator coefficients, plus 2 tangential ones.
/// Parameters as stored: centre x, centre y, kappa 0-5, rho 0-1, all in the camera's tangent space.
const NUM_KAPPAS: usize = 6;
const NUM_NUMERATOR: usize = 3;

impl LensDistortion {
    fn center(&self) -> [f64; 2] {
        [self.0[0], self.0[1]]
    }
    fn kappa(&self, i: usize) -> f64 {
        self.0[2 + i]
    }
    fn rho(&self, i: usize) -> f64 {
        self.0[2 + NUM_KAPPAS + i]
    }

    /// The radial factor and its derivative by r², at r².
    fn radial(&self, r2: f64) -> (f64, f64) {
        let (mut n, mut dn) = (0.0, 0.0);
        for i in (0..NUM_NUMERATOR).rev() {
            n = (n + self.kappa(i)) * r2;
            dn = dn * r2 + (i + 1) as f64 * self.kappa(i);
        }
        n += 1.0;
        let (mut d, mut dd) = (0.0, 0.0);
        for i in (NUM_NUMERATOR..NUM_KAPPAS).rev() {
            d = (d + self.kappa(i)) * r2;
            dd = dd * r2 + (i - NUM_NUMERATOR + 1) as f64 * self.kappa(i);
        }
        d += 1.0;
        (n / d, (dn * d - n * dd) / (d * d))
    }

    /// The forward formula: an undistorted tangent-space point to where the lens shows it.
    pub fn distort(&self, p: [f64; 2]) -> [f64; 2] {
        let c = self.center();
        let d = [p[0] - c[0], p[1] - c[1]];
        let r2 = d[0] * d[0] + d[1] * d[1];
        let (radial, _) = self.radial(r2);
        let (r0, r1) = (self.rho(0), self.rho(1));
        [
            c[0] + d[0] * radial + 2.0 * r0 * d[0] * d[1] + r1 * (r2 + 2.0 * d[0] * d[0]),
            c[1] + d[1] * radial + r0 * (r2 + 2.0 * d[1] * d[1]) + 2.0 * r1 * d[0] * d[1],
        ]
    }

    /// The inverse formula by Newton-Raphson iteration, as Vrui's `LensDistortion::undistort`.
    pub fn undistort(&self, distorted: [f64; 2]) -> [f64; 2] {
        let c = self.center();
        let (r0, r1) = (self.rho(0), self.rho(1));
        let mut p = distorted;
        for _ in 0..20 {
            let d = [p[0] - c[0], p[1] - c[1]];
            let r2 = d[0] * d[0] + d[1] * d[1];
            let (radial, d_radial) = self.radial(r2);
            let fp = [
                c[0] + d[0] * radial + 2.0 * r0 * d[0] * d[1] + r1 * (r2 + 2.0 * d[0] * d[0]) - distorted[0],
                c[1] + d[1] * radial + r0 * (r2 + 2.0 * d[1] * d[1]) + 2.0 * r1 * d[0] * d[1] - distorted[1],
            ];
            if fp[0] * fp[0] + fp[1] * fp[1] < 1.0e-32 {
                break;
            }
            let dr = d_radial * 2.0;
            let j00 = radial + d[0] * dr * d[0] + 2.0 * r0 * d[1] + 6.0 * r1 * d[0];
            let j01 = d[0] * dr * d[1] + 2.0 * r0 * d[0] + 2.0 * r1 * d[1];
            let j10 = d[1] * dr * d[0] + 2.0 * r0 * d[0] + 2.0 * r1 * d[1];
            let j11 = radial + d[1] * dr * d[1] + 2.0 * r1 * d[0] + 6.0 * r0 * d[1];
            let det = j00 * j11 - j01 * j10;
            if det == 0.0 || !det.is_finite() {
                break;
            }
            p[0] -= (j11 * fp[0] - j01 * fp[1]) / det;
            p[1] -= (j00 * fp[1] - j10 * fp[0]) / det;
        }
        p
    }
}

/// The depth image's pixel-to-tangent-space map and its inverse, 2x3 affine, from the depth projection.
fn image_tangent_maps(i: &Intrinsics) -> ([[f64; 3]; 2], [[f64; 3]; 2]) {
    let m = &i.depth_projection;
    let s = -m[2][3];
    let a = [[m[0][0] / s, m[0][1] / s, m[0][3] / s], [m[1][0] / s, m[1][1] / s, m[1][3] / s]];
    let det = a[0][0] * a[1][1] - a[0][1] * a[1][0];
    let inv00 = a[1][1] / det;
    let inv01 = -a[0][1] / det;
    let inv10 = -a[1][0] / det;
    let inv11 = a[0][0] / det;
    let inv = [
        [inv00, inv01, -(inv00 * a[0][2] + inv01 * a[1][2])],
        [inv10, inv11, -(inv10 * a[0][2] + inv11 * a[1][2])],
    ];
    (a, inv)
}

fn apply(m: &[[f64; 3]; 2], p: [f64; 2]) -> [f64; 2] {
    [m[0][0] * p[0] + m[0][1] * p[1] + m[0][2], m[1][0] * p[0] + m[1][1] * p[1] + m[1][2]]
}

/// The grid of template vertices, one per depth pixel: pixel centres, moved where the lens put them when the
/// camera reports a distortion (`DepthImageRenderer::initContext`).
pub fn grid_positions(intrinsics: &Intrinsics, w: usize, h: usize) -> Vec<f32> {
    let mut v = Vec::with_capacity(w * h * 2);
    let lens = &intrinsics.depth_lens_distortion;
    let maps = (!lens.is_identity()).then(|| image_tangent_maps(intrinsics));
    for y in 0..h {
        for x in 0..w {
            let p = [x as f64 + 0.5, y as f64 + 0.5];
            let q = match &maps {
                Some((i2t, t2i)) => apply(t2i, lens.undistort(apply(i2t, p))),
                None => p,
            };
            v.push(q[0] as f32);
            v.push(q[1] as f32);
        }
    }
    v
}

/// For each pixel of an undistorted (pinhole) picture, the camera pixel the lens shows it in, `usize::MAX` outside
/// the camera's picture; None when the lens has no distortion. The set-up resamples with it, so its maths needs no lens.
pub fn undistorted_lookup(intrinsics: &Intrinsics, w: usize, h: usize) -> Option<Vec<usize>> {
    let lens = &intrinsics.depth_lens_distortion;
    if lens.is_identity() {
        return None;
    }
    let (i2t, t2i) = image_tangent_maps(intrinsics);
    let mut table = Vec::with_capacity(w * h);
    let (wf, hf) = (w as f64, h as f64);
    for y in 0..h {
        let py = y as f64 + 0.5;
        for x in 0..w {
            let q = apply(&t2i, lens.distort(apply(&i2t, [x as f64 + 0.5, py])));
            let (sx, sy) = (q[0].floor(), q[1].floor());
            let inside = (0.0..wf).contains(&sx) && (0.0..hf).contains(&sy);
            table.push(if inside { sy as usize * w + sx as usize } else { usize::MAX });
        }
    }
    Some(table)
}

/// `picture` resampled through an `undistorted_lookup` table; `missing` where the camera saw nothing.
pub fn resample<T: Copy>(table: &[usize], picture: &[T], missing: T) -> Vec<T> {
    table.iter().map(|&s| picture.get(s).copied().unwrap_or(missing)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinect_v2_like() -> Intrinsics {
        // A pinhole depth projection (f = 365 px, centre 256, 212) and a lens with barrel and tangential parts.
        let f = 365.0;
        let m = [[1.0 / f, 0.0, 0.0, -256.0 / f], [0.0, 1.0 / f, 0.0, -212.0 / f], [0.0, 0.0, 0.0, -1.0], [0.0, 0.0, -0.001, 1.0]];
        Intrinsics { depth_projection: m, depth_lens_distortion: LensDistortion([0.01, -0.02, 0.09, -0.27, 0.1, 0.0, 0.0, 0.0, 0.001, -0.0005]) }
    }

    #[test]
    fn undistort_inverts_distort() {
        let l = kinect_v2_like().depth_lens_distortion;
        for p in [[0.0, 0.0], [0.3, -0.2], [-0.6, 0.5], [0.7, 0.55]] {
            let q = l.undistort(l.distort(p));
            assert!((q[0] - p[0]).abs() < 1e-12 && (q[1] - p[1]).abs() < 1e-12, "{p:?} -> {q:?}");
        }
    }

    #[test]
    fn identity_lens_keeps_pixel_centres() {
        let mut i = kinect_v2_like();
        i.depth_lens_distortion = LensDistortion::default();
        assert_eq!(grid_positions(&i, 2, 1), vec![0.5, 0.5, 1.5, 0.5]);
    }

    #[test]
    fn grid_moves_pixels_to_undistorted_places() {
        let i = kinect_v2_like();
        let (i2t, t2i) = image_tangent_maps(&i);
        let back = apply(&t2i, apply(&i2t, [10.5, 20.5]));
        assert!((back[0] - 10.5).abs() < 1e-9 && (back[1] - 20.5).abs() < 1e-9);
        let g = grid_positions(&i, 512, 424);
        // A corner pixel moves; distorting its new place again lands on the original pixel centre.
        let (x, y) = (g[0] as f64, g[1] as f64);
        assert!((x - 0.5).abs() > 0.1 || (y - 0.5).abs() > 0.1);
        let d = apply(&t2i, i.depth_lens_distortion.distort(apply(&i2t, [x, y])));
        assert!((d[0] - 0.5).abs() < 1e-3 && (d[1] - 0.5).abs() < 1e-3, "{d:?}");
    }

    #[test]
    fn lookup_finds_the_camera_pixel_of_each_pinhole_pixel() {
        let i = kinect_v2_like();
        let mut plain = i.clone();
        plain.depth_lens_distortion = LensDistortion::default();
        assert!(undistorted_lookup(&plain, 4, 4).is_none());
        let (w, h) = (512, 424);
        let table = undistorted_lookup(&i, w, h).unwrap();
        let g = grid_positions(&i, w, h);
        let mut inside = 0;
        for (j, &s) in table.iter().enumerate().filter(|(_, s)| **s != usize::MAX) {
            inside += 1;
            // The camera pixel's own undistorted place is next to this pinhole pixel's centre.
            let (x, y) = ((j % w) as f64 + 0.5, (j / w) as f64 + 0.5);
            assert!((g[2 * s] as f64 - x).abs() < 1.5 && (g[2 * s + 1] as f64 - y).abs() < 1.5, "{j} -> {s}");
        }
        assert!(inside > w * h / 2, "{inside}");
        assert_eq!(resample(&[1, usize::MAX, 0], &[7u16, 8], 0), vec![8, 0, 7]);
    }
}
