// AR Sandbox TC: sand sculpting with the mouse (the fork's SandSculptTool). A layer of offsets is added to every
// filtered depth frame before it is drawn, so colours, contour lines, water and animations take the sculpted sand as real.
// Copyright (C) 2026 the AR Sandbox TC authors.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use crate::geom::{self, Mat4, Plane, Vec3};

/// The fork's brush: `sandBrushRadius` cm wide, `sandBrushRate` cm a second at its middle.
const RADIUS_CM: f64 = 6.0;
const RATE_CM_S: f64 = 10.0;

pub struct Sculpt {
    width: usize,
    /// Camera space to depth-image pixels and depth value.
    to_image: Mat4,
    up: Vec3,
    /// The lowest and highest valid sand (`elevationRange`) as planes in depth-image space.
    limits: [[f64; 4]; 2],
    elevation: (f64, f64),
    /// Per depth pixel, in depth values; empty when nothing is sculpted.
    offsets: Vec<f32>,
    /// Dirty bounding box `(x0, x1, y0, y1)` of non-zero offsets.
    bounds: Option<(usize, usize, usize, usize)>,
    pub changed: bool,
}

impl Sculpt {
    /// None when the depth projection cannot be inverted.
    pub fn new(size: (usize, usize), depth_projection: &Mat4, base: &Plane, elevation: (f64, f64)) -> Option<Sculpt> {
        let to_image = geom::invert(depth_projection)?;
        let n = geom::mag(base.normal);
        let plane = |e: f64| geom::transpose_multiply(depth_projection, [base.normal[0], base.normal[1], base.normal[2], -(base.offset + e * n)]);
        Some(Sculpt { width: size.0, to_image, up: geom::scale(base.normal, 1.0 / n), limits: [plane(elevation.0), plane(elevation.1)], elevation, offsets: Vec::new(), bounds: None, changed: false })
    }

    pub fn active(&self) -> bool {
        !self.offsets.is_empty()
    }

    pub fn clear(&mut self) {
        self.changed |= self.active();
        self.offsets.clear();
        self.offsets.shrink_to_fit();
        self.bounds = None;
    }

    /// Raises (`sign` 1) or digs (-1) the sand around `at`, a point on the base plane, for `dt` seconds.
    pub fn dab(&mut self, at: Vec3, sign: f64, dt: f64, pixels: usize) {
        if self.width == 0 || pixels == 0 {
            return;
        }
        let image = |p: Vec3| geom::transform_point(&self.to_image, p);
        let c = image(at);
        // One cm up, and one cm across, seen in the depth image.
        let per_cm = image(geom::add(at, self.up))[2] - c[2];
        let across = geom::cross(self.up, if self.up[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] });
        let a = image(geom::add(at, geom::scale(across, 1.0 / geom::mag(across))));
        let px_per_cm = (a[0] - c[0]).hypot(a[1] - c[1]);
        if !(per_cm.is_finite() && px_per_cm.is_finite() && px_per_cm > 0.0) {
            return;
        }
        let height = pixels / self.width;
        let sigma = (RADIUS_CM * px_per_cm / 1.5).max(0.75);
        let reach = sigma * 2.5 + 1.0;
        let span = |c: f64, n: usize| ((c - reach).floor().max(0.0) as usize, ((c + reach).ceil().max(0.0) as usize).min(n));
        let ((x0, x1), (y0, y1)) = (span(c[0], self.width), span(c[1], height));
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        if self.offsets.is_empty() {
            self.offsets = vec![0.0; pixels];
        }
        let delta = sign * RATE_CM_S * dt * per_cm;
        // Never more than the whole valid range away, so digging back out never takes longer than building up.
        let limit = ((self.elevation.1 - self.elevation.0) * per_cm.abs()) as f32;
        let two_sigma2 = 2.0 * sigma * sigma;
        for y in y0..y1 {
            let dy = y as f64 + 0.5 - c[1];
            let dy2 = dy * dy;
            let row = &mut self.offsets[y * self.width + x0..y * self.width + x1];
            for (k, o) in row.iter_mut().enumerate() {
                let dx = (x0 + k) as f64 + 0.5 - c[0];
                *o = (*o + (delta * (-(dx * dx + dy2) / two_sigma2).exp()) as f32).clamp(-limit, limit);
            }
        }
        self.bounds = Some(match self.bounds {
            Some((bx0, bx1, by0, by1)) => (bx0.min(x0), bx1.max(x1), by0.min(y0), by1.max(y1)),
            None => (x0, x1, y0, y1),
        });
        self.changed = true;
    }

    /// The depth frame with the sculpting added, held inside the valid heights (the fork keeps it off the filter's
    /// planes by one depth unit).
    pub fn apply(&self, depth: &[f32]) -> Vec<f32> {
        let mut out = Vec::new();
        self.apply_into(depth, &mut out);
        out
    }

    /// Same as `apply`, reusing `out`'s allocation.
    pub fn apply_into(&self, depth: &[f32], out: &mut Vec<f32>) {
        out.clear();
        out.extend_from_slice(depth);
        if !self.active() || self.width == 0 || self.limits[0][2] == 0.0 || self.limits[1][2] == 0.0 {
            return;
        }
        let Some((x0, x1, y0, y1)) = self.bounds else { return };
        let height = out.len().min(self.offsets.len()) / self.width;
        let (x1, y1) = (x1.min(self.width), y1.min(height));
        let (p0, p1) = (&self.limits[0], &self.limits[1]);
        let (inv0, inv1) = (-1.0 / p0[2], -1.0 / p1[2]);
        for y in y0..y1 {
            let py = y as f64 + 0.5;
            let base0 = p0[1] * py + p0[3];
            let base1 = p1[1] * py + p1[3];
            let start = y * self.width + x0;
            let end = y * self.width + x1;
            let offsets = &self.offsets[start..end];
            let dst = &mut out[start..end];
            for (k, (&o, d)) in offsets.iter().zip(dst.iter_mut()).enumerate() {
                if o == 0.0 {
                    continue;
                }
                let px = (x0 + k) as f64 + 0.5;
                let a = (p0[0] * px + base0) * inv0;
                let b = (p1[0] * px + base1) * inv1;
                *d = (f64::from(*d + o)).min(a.max(b) - 1.0).max(a.min(b) + 1.0) as f32;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Depth pixels are camera space; the camera looks down at sand 100 deep, so 1 cm up is 1 less depth.
    fn flat() -> Sculpt {
        let identity = std::array::from_fn(|i| std::array::from_fn(|j| f64::from(u8::from(i == j))));
        Sculpt::new((64, 48), &identity, &Plane { normal: [0.0, 0.0, -1.0], offset: -100.0 }, (-10.0, 25.0)).expect("invertible")
    }

    #[test]
    fn left_raises_right_digs_and_the_valid_range_holds() {
        let mut s = flat();
        let sand = vec![100.0f32; 64 * 48];
        s.dab([32.0, 24.0, 100.0], 1.0, 0.1, sand.len());
        let up = s.apply(&sand);
        let mid = 24 * 64 + 32;
        assert!((100.0 - up[mid] - 1.0).abs() < 0.02, "1 cm up after 0.1 s: {}", up[mid]);
        assert_eq!(up[0], 100.0, "far away untouched");
        for _ in 0..100 {
            s.dab([32.0, 24.0, 100.0], 1.0, 0.1, sand.len());
        }
        assert_eq!(s.apply(&sand)[mid], 76.0, "stops 1 below the highest valid sand, 25 cm");
        for _ in 0..300 {
            s.dab([32.0, 24.0, 100.0], -1.0, 0.1, sand.len());
        }
        assert_eq!(s.apply(&sand)[mid], 109.0, "and above the lowest, -10 cm");
        s.clear();
        assert!(s.changed && !s.active() && s.apply(&sand) == sand);
        // Clicking far outside the image does not allocate or mark changed.
        s.changed = false;
        s.dab([1000.0, 1000.0, 100.0], 1.0, 0.1, sand.len());
        assert!(!s.changed && !s.active());
        // apply_into matches apply bit-for-bit and reuses the buffer.
        s.dab([32.0, 24.0, 100.0], 1.0, 0.1, sand.len());
        let mut buf = Vec::with_capacity(sand.len());
        s.apply_into(&sand, &mut buf);
        let ptr = buf.as_ptr();
        assert_eq!(buf, s.apply(&sand));
        s.apply_into(&sand, &mut buf);
        assert_eq!(buf.as_ptr(), ptr);
    }
}
