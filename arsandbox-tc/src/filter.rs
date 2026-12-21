// AR Sandbox TC: the depth filter (part 2, depth pipeline).
// Copyright (C) 2026 the AR Sandbox TC authors. Port of FrameFilter.cpp from the AR Sandbox (Oliver Kreylos, GPL 2
// or later), kept arithmetic for arithmetic so its output matches the C++ filter bit for bit.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use crate::depth::{PixelCorrection, NO_READING};
use crate::geom::{mag, transpose_multiply, Mat4, Plane};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

/// An empty averaging slot. The C++ program's 2048 is a reading for sensors with a wider range than the Kinect v1;
/// `NO_READING` is never stored, so a slot holding it is empty for any sensor.
const INVALID_SAMPLE: u16 = NO_READING;
const COMPACT_MAX_SLOTS: usize = 1024;
const COMPACT_MAX_RAW: u16 = 2046;
const U32_VAR_MAX_SLOTS: usize = 32;
const U32_VAR_MAX_VARIANCE: u32 = 8187;

/// The filter's settings, with the sandbox's defaults (`Sandbox.cpp`, not the filter class's own).
#[derive(Clone, Debug)]
pub struct FilterSettings {
    pub num_averaging_slots: u32,
    pub min_num_samples: u32,
    pub max_variance: u32,
    pub hysteresis: f32,
    pub spatial_filter: bool,
}

impl Default for FilterSettings {
    fn default() -> Self {
        FilterSettings { num_averaging_slots: 30, min_num_samples: 10, max_variance: 2, hysteresis: 0.1, spatial_filter: true }
    }
}

/// Structure-of-arrays running statistics per pixel.
enum Stats {
    /// Exact for `num_slots <= 1024` and accepted readings `<= 2046` (10 bytes/pixel instead of 24).
    /// `count <= 1024`, `sum <= 2_095_104`, `sum_sq <= 4_286_582_784 <= u32::MAX`.
    Compact { count: Vec<u16>, sum: Vec<u32>, sum_sq: Vec<u32> },
    /// General path for any `num_slots` and any `u16` sensor reading; variance check uses `u128` so it never wraps.
    Wide { count: Vec<u32>, sum: Vec<u64>, sum_sq: Vec<u64> },
}

impl Stats {
    fn new(n: usize, num_slots: usize) -> Self {
        if num_slots <= COMPACT_MAX_SLOTS {
            Stats::Compact { count: vec![0; n], sum: vec![0; n], sum_sq: vec![0; n] }
        } else {
            Stats::Wide { count: vec![0; n], sum: vec![0; n], sum_sq: vec![0; n] }
        }
    }

    #[cold]
    fn promote_to_wide(&mut self) {
        if let Stats::Compact { count, sum, sum_sq } = self {
            let count = count.iter().map(|&v| u32::from(v)).collect();
            let sum = sum.iter().map(|&v| u64::from(v)).collect();
            let sum_sq = sum_sq.iter().map(|&v| u64::from(v)).collect();
            *self = Stats::Wide { count, sum, sum_sq };
        }
    }
}

/// Precomputed integer acceptance range `(lo, span)` when planes are axis-aligned and no per-pixel correction exists.
/// Matches `min_d >= 0.0 && max_d <= 0.0 && new != NO_READING` bit-for-bit via `new.wrapping_sub(lo) <= span`.
#[derive(Clone, Copy)]
enum FastRange {
    None,
    Empty,
    Interval { lo: u16, span: u16, hi: u16 },
}

/// The synchronous filter: every input frame gives exactly one output frame.
pub struct FrameFilter {
    width: usize,
    height: usize,
    correction: Vec<PixelCorrection>,
    has_correction: bool,
    min_plane: [f32; 4],
    max_plane: [f32; 4],
    fast_range: FastRange,
    num_slots: usize,
    averaging: Vec<u16>,
    slot: usize,
    /// Per pixel: samples, their sum and the sum of their squares (SoA, compact when Kinect-range & `<= 1024` slots).
    stats: Stats,
    min_num_samples: u32,
    max_variance: u32,
    hysteresis: f32,
    spatial_filter: bool,
    valid: Vec<f32>,
    output: Vec<f32>,
    scratch: Vec<f32>,
    scratch2: Vec<f32>,
}

fn plane_to_depth_image(projection: &Mat4, normal: [f64; 3], w: f64) -> [f64; 4] {
    transpose_multiply(projection, [normal[0], normal[1], normal[2], w])
}

#[inline]
fn accepts_raw_plane(minp: [f32; 4], maxp: [f32; 4], px: f32, py: f32, cval: f32) -> bool {
    let min_d = minp[0] * px + minp[1] * py + minp[2] * cval + minp[3];
    let max_d = maxp[0] * px + maxp[1] * py + maxp[2] * cval + maxp[3];
    min_d >= 0.0 && max_d <= 0.0
}

#[inline]
fn horizontal_smooth_copy(src: &[f32], dst: &mut [f32]) {
    let w = src.len();
    dst[0] = (src[0] * 2.0 + src[1]) / 3.0;
    let mid_dst = &mut dst[1..w - 1];
    let left = &src[..w - 2];
    let center = &src[1..w - 1];
    let right = &src[2..w];
    for (((d, &l), &c), &r) in mid_dst.iter_mut().zip(left).zip(center).zip(right) {
        *d = (l + c * 2.0 + r) * 0.25;
    }
    dst[w - 1] = (src[w - 2] + src[w - 1] * 2.0) / 3.0;
}

/// Fused vertical + horizontal pass 0 reading immutable `src` directly into `dst` (row stays L1-resident).
fn spatial_pass0(src: &[f32], dst: &mut [f32], row_buf: &mut [f32], w: usize, h: usize) {
    let buf = &mut row_buf[..w];
    {
        let c = &src[..w];
        let n = &src[w..2 * w];
        for ((b, &cv), &nv) in buf.iter_mut().zip(c).zip(n) {
            *b = (cv * 2.0 + nv) / 3.0;
        }
        horizontal_smooth_copy(buf, &mut dst[..w]);
    }
    for y in 1..h - 1 {
        let base = y * w;
        let p = &src[base - w..base];
        let c = &src[base..base + w];
        let n = &src[base + w..base + 2 * w];
        for (((b, &pv), &cv), &nv) in buf.iter_mut().zip(p).zip(c).zip(n) {
            *b = (pv + cv * 2.0 + nv) * 0.25;
        }
        horizontal_smooth_copy(buf, &mut dst[base..base + w]);
    }
    {
        let base = (h - 1) * w;
        let p = &src[base - w..base];
        let c = &src[base..base + w];
        for ((b, &pv), &cv) in buf.iter_mut().zip(p).zip(c) {
            *b = (pv + cv * 2.0) / 3.0;
        }
        horizontal_smooth_copy(buf, &mut dst[base..base + w]);
    }
}

/// Fused in-place vertical + horizontal pass 1 using two 1-row L1-resident buffers (halves memory traffic).
fn spatial_pass1(data: &mut [f32], last_row: &mut [f32], row_buf: &mut [f32], w: usize, h: usize) {
    let last = &mut last_row[..w];
    let buf = &mut row_buf[..w];
    let (first, mut rest) = data.split_at_mut(w);
    {
        let next = &rest[..w];
        for (((b, pv), &cv), &nv) in buf.iter_mut().zip(last.iter_mut()).zip(first.iter()).zip(next) {
            *pv = cv;
            *b = (cv * 2.0 + nv) / 3.0;
        }
        horizontal_smooth_copy(buf, first);
    }
    for _ in 1..h - 1 {
        let (mid, tail) = rest.split_at_mut(w);
        let next = &tail[..w];
        for (((b, pv), &cv), &nv) in buf.iter_mut().zip(last.iter_mut()).zip(mid.iter()).zip(next) {
            *b = (*pv + cv * 2.0 + nv) * 0.25;
            *pv = cv;
        }
        horizontal_smooth_copy(buf, mid);
        rest = tail;
    }
    for ((b, &pv), &cv) in buf.iter_mut().zip(last.iter()).zip(rest.iter()) {
        *b = (pv + cv * 2.0) / 3.0;
    }
    horizontal_smooth_copy(buf, rest);
}

impl FrameFilter {
    /// `correction` holds one entry per pixel, or is empty for none.
    pub fn new(
        width: usize,
        height: usize,
        num_slots: u32,
        correction: Vec<PixelCorrection>,
        depth_projection: &Mat4,
        base_plane: &Plane,
    ) -> FrameFilter {
        let n = width.checked_mul(height).expect("filter frame size overflow");
        let has_correction = correction.len() == n && correction.iter().any(|c| c.scale != 1.0 || c.offset != 0.0);
        let correction = if has_correction { correction } else { Vec::new() };
        let mut bp = plane_to_depth_image(depth_projection, base_plane.normal, -base_plane.offset);
        let len = mag([bp[0], bp[1], bp[2]]);
        for c in &mut bp {
            *c /= len;
        }
        let mut valid = Vec::with_capacity(n);
        for y in 0..height {
            for x in 0..width {
                valid.push((-((x as f64 + 0.5) * bp[0] + (y as f64 + 0.5) * bp[1] + bp[3]) / bp[2]) as f32);
            }
        }
        let num_slots = num_slots.max(1);
        let slots = num_slots as usize;
        let mut f = FrameFilter {
            width,
            height,
            correction,
            has_correction,
            min_plane: [0.0; 4],
            max_plane: [0.0; 4],
            fast_range: FastRange::None,
            num_slots: slots,
            averaging: vec![INVALID_SAMPLE; slots.checked_mul(n).expect("averaging buffer size overflow")],
            slot: 0,
            stats: Stats::new(n, slots),
            min_num_samples: num_slots.div_ceil(2),
            max_variance: 4,
            hysteresis: 0.1,
            spatial_filter: true,
            valid,
            output: vec![0.0; n],
            scratch: vec![0.0; width],
            scratch2: vec![0.0; width],
        };
        f.set_valid_depth_interval(0, 2046);
        f
    }

    /// Builds the filter exactly as the sandbox does (`Sandbox.cpp`, "Create the frame filter object").
    pub fn for_sandbox(
        width: usize,
        height: usize,
        settings: &FilterSettings,
        correction: Vec<PixelCorrection>,
        depth_projection: &Mat4,
        base_plane: &Plane,
        elevation_range: (f64, f64),
    ) -> FrameFilter {
        let mut f = FrameFilter::new(width, height, settings.num_averaging_slots, correction, depth_projection, base_plane);
        f.set_valid_elevation_interval(depth_projection, base_plane, elevation_range.0, elevation_range.1);
        // More samples than slots would never be reached, and the sand would stay flat.
        f.min_num_samples = settings.min_num_samples.min(settings.num_averaging_slots.max(1));
        f.max_variance = settings.max_variance;
        f.hysteresis = settings.hysteresis;
        f.spatial_filter = settings.spatial_filter;
        f
    }

    fn recompute_fast_range(&mut self) {
        if self.has_correction
            || self.min_plane[0] != 0.0
            || self.min_plane[1] != 0.0
            || self.max_plane[0] != 0.0
            || self.max_plane[1] != 0.0
        {
            self.fast_range = FastRange::None;
            return;
        }
        let (minp, maxp) = (self.min_plane, self.max_plane);
        let mut lo = None;
        let mut hi = 0u16;
        let mut contiguous = true;
        for v in 0..NO_READING {
            let ok = accepts_raw_plane(minp, maxp, 0.5, 0.5, f32::from(v));
            match (lo, ok) {
                (None, true) => {
                    lo = Some(v);
                    hi = v;
                }
                (Some(_), true) => {
                    if v != hi + 1 {
                        contiguous = false;
                        break;
                    }
                    hi = v;
                }
                _ => {}
            }
        }
        self.fast_range = if !contiguous {
            FastRange::None
        } else if let Some(lo) = lo {
            FastRange::Interval { lo, span: hi - lo, hi }
        } else {
            FastRange::Empty
        };
    }

    pub fn set_valid_depth_interval(&mut self, min: u32, max: u32) {
        self.min_plane = [0.0, 0.0, 1.0, -(min as f32) + 0.5];
        self.max_plane = [0.0, 0.0, 1.0, -(max as f32) - 0.5];
        self.recompute_fast_range();
    }

    pub fn set_valid_elevation_interval(&mut self, projection: &Mat4, base: &Plane, min_elev: f64, max_elev: f64) {
        let nmag = mag(base.normal);
        let min_dic = plane_to_depth_image(projection, base.normal, -(base.offset + min_elev * nmag));
        let s = -1.0 / mag([min_dic[0], min_dic[1], min_dic[2]]);
        for i in 0..4 {
            self.max_plane[i] = (min_dic[i] * s) as f32;
        }
        let max_dic = plane_to_depth_image(projection, base.normal, -(base.offset + max_elev * nmag));
        let s = -1.0 / mag([max_dic[0], max_dic[1], max_dic[2]]);
        for i in 0..4 {
            self.min_plane[i] = (max_dic[i] * s) as f32;
        }
        self.recompute_fast_range();
    }

    /// Enters one raw frame and returns the filtered frame (`FrameFilter::filterThreadMethod`, one iteration).
    pub fn process(&mut self, raw: &[u16]) -> &[f32] {
        let (w, h) = (self.width, self.height);
        let n = w * h;
        assert_eq!(raw.len(), n, "raw frame size does not match the filter");
        let ab_base = self.slot * n;

        if matches!(self.fast_range, FastRange::Interval { hi, .. } if hi > COMPACT_MAX_RAW) {
            self.stats.promote_to_wide();
        }

        match (&mut self.stats, self.fast_range, self.has_correction) {
            (Stats::Compact { count, sum, sum_sq }, FastRange::Interval { lo, span, .. }, false) => {
                let ab_row = &mut self.averaging[ab_base..ab_base + n];
                let hysteresis = self.hysteresis;
                if self.num_slots <= U32_VAR_MAX_SLOTS && self.max_variance <= U32_VAR_MAX_VARIANCE {
                    let (mns, mv) = (self.min_num_samples as u16, self.max_variance);
                    let mut raw_chunks = raw.chunks_exact(16);
                    let mut ab_chunks = ab_row.chunks_exact_mut(16);
                    let mut cnt_chunks = count.chunks_exact_mut(16);
                    let mut s1_chunks = sum.chunks_exact_mut(16);
                    let mut s2_chunks = sum_sq.chunks_exact_mut(16);
                    let mut val_chunks = self.valid.chunks_exact_mut(16);
                    for (((((rc, abc), cc), s1c), s2c), vc) in raw_chunks
                        .by_ref()
                        .zip(ab_chunks.by_ref())
                        .zip(cnt_chunks.by_ref())
                        .zip(s1_chunks.by_ref())
                        .zip(s2_chunks.by_ref())
                        .zip(val_chunks.by_ref())
                    {
                        let mut mask = 0u16;
                        for k in 0..16 {
                            let new = rc[k];
                            mask |= u16::from(new.wrapping_sub(lo) <= span && new != abc[k]) << k;
                        }
                        if mask == 0 {
                            continue;
                        }
                        while mask != 0 {
                            let k = mask.trailing_zeros() as usize;
                            mask &= mask - 1;
                            let new = rc[k];
                            let prev = abc[k];
                            abc[k] = new;
                            let new32 = u32::from(new);
                            let (c, sum1, sum2) = if prev != INVALID_SAMPLE {
                                let old32 = u32::from(prev);
                                (cc[k], s1c[k] + new32 - old32, s2c[k] + new32 * new32 - old32 * old32)
                            } else {
                                (cc[k] + 1, s1c[k] + new32, s2c[k] + new32 * new32)
                            };
                            cc[k] = c;
                            s1c[k] = sum1;
                            s2c[k] = sum2;
                            let c32 = u32::from(c);
                            if c >= mns && sum2 * c32 <= mv * c32 * c32 + sum1 * sum1 {
                                let filtered = sum1 as f32 / c32 as f32;
                                if (filtered - vc[k]).abs() >= hysteresis {
                                    vc[k] = filtered;
                                }
                            }
                        }
                    }
                    for (((((&new, old), cnt), s1), s2), val) in raw_chunks
                        .remainder()
                        .iter()
                        .zip(ab_chunks.into_remainder())
                        .zip(cnt_chunks.into_remainder())
                        .zip(s1_chunks.into_remainder())
                        .zip(s2_chunks.into_remainder())
                        .zip(val_chunks.into_remainder())
                    {
                        if new.wrapping_sub(lo) > span || new == *old {
                            continue;
                        }
                        let prev = *old;
                        *old = new;
                        let new32 = u32::from(new);
                        let (c, sum1, sum2) = if prev != INVALID_SAMPLE {
                            let old32 = u32::from(prev);
                            (*cnt, *s1 + new32 - old32, *s2 + new32 * new32 - old32 * old32)
                        } else {
                            (*cnt + 1, *s1 + new32, *s2 + new32 * new32)
                        };
                        *cnt = c;
                        *s1 = sum1;
                        *s2 = sum2;
                        let c32 = u32::from(c);
                        if c >= mns && sum2 * c32 <= mv * c32 * c32 + sum1 * sum1 {
                            let filtered = sum1 as f32 / c32 as f32;
                            if (filtered - *val).abs() >= hysteresis {
                                *val = filtered;
                            }
                        }
                    }
                } else {
                    let (mns, mv) = (self.min_num_samples as u16, u64::from(self.max_variance));
                    for (((((&new, old), cnt), s1), s2), val) in raw
                        .iter()
                        .zip(ab_row.iter_mut())
                        .zip(count.iter_mut())
                        .zip(sum.iter_mut())
                        .zip(sum_sq.iter_mut())
                        .zip(self.valid.iter_mut())
                    {
                        if new.wrapping_sub(lo) > span || new == *old {
                            continue;
                        }
                        let prev = *old;
                        *old = new;
                        let new32 = u32::from(new);
                        let (c, sum1, sum2) = if prev != INVALID_SAMPLE {
                            let old32 = u32::from(prev);
                            (*cnt, *s1 + new32 - old32, *s2 + new32 * new32 - old32 * old32)
                        } else {
                            (*cnt + 1, *s1 + new32, *s2 + new32 * new32)
                        };
                        *cnt = c;
                        *s1 = sum1;
                        *s2 = sum2;
                        let c64 = u64::from(c);
                        let s1_64 = u64::from(sum1);
                        let s2_64 = u64::from(sum2);
                        if c >= mns && s2_64 * c64 <= mv * c64 * c64 + s1_64 * s1_64 {
                            let filtered = sum1 as f32 / c as f32;
                            if (filtered - *val).abs() >= hysteresis {
                                *val = filtered;
                            }
                        }
                    }
                }
            }
            (_, FastRange::Empty, _) => {}
            _ => {
                let resume = match (&mut self.stats, self.has_correction) {
                    (Stats::Compact { count, sum, sum_sq }, has_corr) => {
                        let (minp, maxp) = (self.min_plane, self.max_plane);
                        let (mns, mv) = (self.min_num_samples as u16, u64::from(self.max_variance));
                        let hysteresis = self.hysteresis;
                        let ab_row = &mut self.averaging[ab_base..ab_base + n];
                        let mut promote_at = None;
                        'rows: for y in 0..h {
                            let py = y as f32 + 0.5;
                            let min_py = minp[1] * py;
                            let max_py = maxp[1] * py;
                            let row_start = y * w;
                            let row_end = row_start + w;
                            let raw_row = &raw[row_start..row_end];
                            let ab_r = &mut ab_row[row_start..row_end];
                            let cnt_r = &mut count[row_start..row_end];
                            let s1_r = &mut sum[row_start..row_end];
                            let s2_r = &mut sum_sq[row_start..row_end];
                            let val_r = &mut self.valid[row_start..row_end];
                            let corr_r = if has_corr { &self.correction[row_start..row_end] } else { &[] };
                            for x in 0..w {
                                let new = raw_row[x];
                                let prev = ab_r[x];
                                // Check unchanged/invalid BEFORE loading pixel correction or evaluating planes.
                                if new == NO_READING || new == prev {
                                    continue;
                                }
                                let pdc = if has_corr { corr_r[x] } else { PixelCorrection::IDENTITY };
                                let cval = if has_corr { pdc.correct(f32::from(new)) } else { f32::from(new) };
                                let px = x as f32 + 0.5;
                                let min_d = (minp[0] * px + min_py) + minp[2] * cval + minp[3];
                                let max_d = (maxp[0] * px + max_py) + maxp[2] * cval + maxp[3];
                                if min_d < 0.0 || max_d > 0.0 {
                                    continue;
                                }
                                if new > COMPACT_MAX_RAW {
                                    promote_at = Some(row_start + x);
                                    break 'rows;
                                }
                                ab_r[x] = new;
                                let new32 = u32::from(new);
                                let (c, sum1, sum2) = if prev != INVALID_SAMPLE {
                                    let old32 = u32::from(prev);
                                    (cnt_r[x], s1_r[x] + new32 - old32, s2_r[x] + new32 * new32 - old32 * old32)
                                } else {
                                    (cnt_r[x] + 1, s1_r[x] + new32, s2_r[x] + new32 * new32)
                                };
                                cnt_r[x] = c;
                                s1_r[x] = sum1;
                                s2_r[x] = sum2;
                                let c64 = u64::from(c);
                                let s1_64 = u64::from(sum1);
                                let s2_64 = u64::from(sum2);
                                if c >= mns && s2_64 * c64 <= mv * c64 * c64 + s1_64 * s1_64 {
                                    let mean = sum1 as f32 / c as f32;
                                    let filtered = if has_corr { pdc.correct(mean) } else { mean };
                                    if (filtered - val_r[x]).abs() >= hysteresis {
                                        val_r[x] = filtered;
                                    }
                                }
                            }
                        }
                        promote_at
                    }
                    (Stats::Wide { .. }, _) => Some(0),
                };
                if let Some(start) = resume {
                    self.stats.promote_to_wide();
                    if let Stats::Wide { count, sum, sum_sq } = &mut self.stats {
                        let (minp, maxp) = (self.min_plane, self.max_plane);
                        let (mns, mv) = (self.min_num_samples, u128::from(self.max_variance));
                        let hysteresis = self.hysteresis;
                        let has_corr = self.has_correction;
                        let ab_row = &mut self.averaging[ab_base..ab_base + n];
                        let y0 = start / w;
                        let x0 = start % w;
                        for y in y0..h {
                            let py = y as f32 + 0.5;
                            let min_py = minp[1] * py;
                            let max_py = maxp[1] * py;
                            let row_start = y * w;
                            let xs = if y == y0 { x0 } else { 0 };
                            for x in xs..w {
                                let i = row_start + x;
                                let new = raw[i];
                                if new == NO_READING {
                                    continue;
                                }
                                let pdc = if has_corr { self.correction[i] } else { PixelCorrection::IDENTITY };
                                let cval = if has_corr { pdc.correct(f32::from(new)) } else { f32::from(new) };
                                let px = x as f32 + 0.5;
                                let min_d = (minp[0] * px + min_py) + minp[2] * cval + minp[3];
                                let max_d = (maxp[0] * px + max_py) + maxp[2] * cval + maxp[3];
                                if min_d < 0.0 || max_d > 0.0 || new == ab_row[i] {
                                    continue;
                                }
                                let prev = ab_row[i];
                                ab_row[i] = new;
                                let new64 = u64::from(new);
                                let (c, sum1, sum2) = if prev != INVALID_SAMPLE {
                                    let old64 = u64::from(prev);
                                    (count[i], sum[i] + new64 - old64, sum_sq[i] + new64 * new64 - old64 * old64)
                                } else {
                                    (count[i] + 1, sum[i] + new64, sum_sq[i] + new64 * new64)
                                };
                                count[i] = c;
                                sum[i] = sum1;
                                sum_sq[i] = sum2;
                                let c128 = u128::from(c);
                                let s1_128 = u128::from(sum1);
                                let s2_128 = u128::from(sum2);
                                if c >= mns && s2_128 * c128 <= mv * c128 * c128 + s1_128 * s1_128 {
                                    let mean = sum1 as f32 / c as f32;
                                    let filtered = if has_corr { pdc.correct(mean) } else { mean };
                                    if (filtered - self.valid[i]).abs() >= hysteresis {
                                        self.valid[i] = filtered;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        self.slot += 1;
        if self.slot == self.num_slots {
            self.slot = 0;
        }

        if self.spatial_filter && w >= 2 && h >= 2 {
            spatial_pass0(&self.valid, &mut self.output, &mut self.scratch, w, h);
            spatial_pass1(&mut self.output, &mut self.scratch, &mut self.scratch2, w, h);
            &self.output
        } else {
            &self.valid
        }
    }
}

struct Shared {
    input: Option<Vec<u16>>,
    output: Option<Vec<f32>>,
    recycle_out: Option<Vec<f32>>,
    stop: bool,
}

/// The filter on its own thread: raw frames in, newest result out; latest value wins, frames may be skipped.
pub struct FilterThread {
    shared: Arc<(Mutex<Shared>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

impl FilterThread {
    pub fn start(mut filter: FrameFilter) -> FilterThread {
        let shared = Arc::new((Mutex::new(Shared { input: None, output: None, recycle_out: None, stop: false }), Condvar::new()));
        let s = shared.clone();
        let thread = std::thread::spawn(move || loop {
            let (raw, mut recycled) = {
                let mut g = s.0.lock().unwrap();
                while g.input.is_none() && !g.stop {
                    g = s.1.wait(g).unwrap();
                }
                if g.stop {
                    return;
                }
                (g.input.take().unwrap(), g.recycle_out.take())
            };
            let out_len = filter.width * filter.height;
            let data = if filter.spatial_filter && filter.width >= 2 && filter.height >= 2 {
                let _ = filter.process(&raw);
                let mut buf = recycled.filter(|b| b.len() == out_len).unwrap_or_else(|| vec![0.0; out_len]);
                // Swap directly out of `filter.output` (completely overwritten on the next spatial frame): zero memcpy.
                std::mem::swap(&mut buf, &mut filter.output);
                buf
            } else {
                let src = filter.process(&raw);
                let mut buf = recycled.take().unwrap_or_else(|| Vec::with_capacity(out_len));
                buf.clear();
                buf.extend_from_slice(src);
                buf
            };
            let mut g = s.0.lock().unwrap();
            if let Some(old) = g.output.replace(data) {
                if g.recycle_out.is_none() && old.capacity() >= out_len {
                    g.recycle_out = Some(old);
                }
            }
            s.1.notify_all();
        });
        FilterThread { shared, thread: Some(thread) }
    }

    /// A sink for a depth source.
    pub fn sink(&self) -> impl FnMut(crate::depth::RawFrame) + Send + 'static {
        let s = self.shared.clone();
        move |f| {
            s.0.lock().unwrap().input = Some(f.data);
            s.1.notify_all();
        }
    }

    /// The newest filtered frame, if one arrived since the last call.
    pub fn take_new(&self) -> Option<Vec<f32>> {
        self.shared.0.lock().unwrap().output.take()
    }

    /// Swaps the newest filtered frame into `dst`, recycling `dst`'s previous allocation inside the filter thread.
    pub fn take_new_into(&self, dst: &mut Vec<f32>) -> bool {
        let mut g = self.shared.0.lock().unwrap();
        let Some(new_out) = g.output.take() else {
            return false;
        };
        let min_cap = new_out.len();
        let old = std::mem::replace(dst, new_out);
        if g.recycle_out.is_none() && old.capacity() >= min_cap {
            g.recycle_out = Some(old);
        }
        true
    }
}

impl Drop for FilterThread {
    fn drop(&mut self) {
        self.shared.0.lock().unwrap_or_else(|e| e.into_inner()).stop = true;
        self.shared.1.notify_all();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Camera looks straight down from 100 above the base plane; raw depth = 10 * distance, as the synthetic scenes.
    fn ortho() -> Mat4 {
        [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, -0.1, 0.0], [0.0, 0.0, 0.0, 1.0]]
    }
    fn base() -> Plane {
        Plane { normal: [0.0, 0.0, 1.0], offset: -100.0 }
    }
    fn filter(w: usize, h: usize) -> FrameFilter {
        let mut s = FilterSettings::default();
        s.spatial_filter = false;
        FrameFilter::for_sandbox(w, h, &s, vec![], &ortho(), &base(), (-10.0, 25.0))
    }

    #[test]
    fn starts_at_the_base_plane() {
        let mut f = filter(2, 2);
        // Raw 2047 is outside the valid range, so nothing is stable yet: the output is the base plane (raw 1000).
        assert_eq!(f.process(&[2047; 4]), &[1000.0; 4]);
    }

    #[test]
    fn no_reading_is_never_a_sample() {
        let mut f = filter(1, 1);
        f.set_valid_depth_interval(0, u32::from(u16::MAX));
        for _ in 0..30 {
            f.process(&[NO_READING]);
        }
        assert_eq!(f.process(&[NO_READING]), &[1000.0]);
    }

    #[test]
    fn stable_after_min_samples_only() {
        let mut f = filter(1, 1);
        for _ in 0..9 {
            assert_eq!(f.process(&[900])[0], 1000.0);
        }
        assert_eq!(f.process(&[900])[0], 900.0);
    }

    #[test]
    fn noisy_pixel_is_not_stable() {
        let mut f = filter(1, 1);
        for i in 0..30 {
            f.process(&[if i % 2 == 0 { 880 } else { 920 }]);
        }
        assert_eq!(f.process(&[900])[0], 1000.0);
    }

    #[test]
    fn many_slots_do_not_wrap_noise_into_stable() {
        // 750 and 1075 in turn over 100 slots: in 32 bits the sums wrap so that the variance test passes (the C++).
        let mut s = FilterSettings { num_averaging_slots: 100, spatial_filter: false, ..FilterSettings::default() };
        let mut f = FrameFilter::for_sandbox(1, 1, &s, vec![], &ortho(), &base(), (-10.0, 25.0));
        for i in 0..200 {
            f.process(&[if i % 2 == 0 { 750 } else { 1075 }]);
        }
        assert_eq!(f.process(&[750])[0], 1000.0);
        // More samples needed than there are slots: as many as there are.
        (s.num_averaging_slots, s.min_num_samples) = (5, 40);
        let mut f = FrameFilter::for_sandbox(1, 1, &s, vec![], &ortho(), &base(), (-10.0, 25.0));
        for _ in 0..4 {
            assert_eq!(f.process(&[900])[0], 1000.0);
        }
        assert_eq!(f.process(&[900])[0], 900.0);
    }

    #[test]
    fn hysteresis_holds_small_changes() {
        let mut f = filter(1, 1);
        for _ in 0..30 {
            f.process(&[900]);
        }
        // One sample of 902 moves the mean by 2/30 < 0.1: held.
        assert_eq!(f.process(&[902])[0], 900.0);
        // A second one moves it by 4/30 >= 0.1: taken.
        assert!((f.process(&[902])[0] - (900.0 + 4.0 / 30.0)).abs() < 1e-3);
    }

    #[test]
    fn valid_range_planes() {
        // Elevation -10..25 above the plane at raw 1000 means raw 750..1100 is valid.
        let mut f = filter(1, 1);
        for _ in 0..30 {
            f.process(&[1150]);
        }
        assert_eq!(f.process(&[1150])[0], 1000.0);
        let mut f = filter(1, 1);
        for _ in 0..30 {
            f.process(&[1090]);
        }
        assert_eq!(f.process(&[1090])[0], 1090.0);
    }

    #[test]
    fn spatial_pass_smooths_a_spike() {
        let mut s = FilterSettings::default();
        s.min_num_samples = 1;
        let mut f = FrameFilter::for_sandbox(3, 3, &s, vec![], &ortho(), &base(), (-10.0, 25.0));
        let mut raw = [1000u16; 9];
        raw[4] = 900;
        let out = f.process(&raw).to_vec();
        assert!(out[4] > 900.0 && out[4] < 1000.0);
        assert!(out[0] < 1000.0);
        assert!((out[0] - out[8]).abs() < 1e-3);
    }

    // Exact copy of the original unoptimized FrameFilter algorithm used as a bit-for-bit oracle.
    fn ref_process(
        w: usize,
        h: usize,
        num_slots: usize,
        slot: &mut usize,
        ab: &mut [u16],
        stats: &mut [u64],
        valid: &mut [f32],
        output: &mut [f32],
        corr: &[PixelCorrection],
        minp: [f32; 4],
        maxp: [f32; 4],
        mns: u64,
        mv: u64,
        hyst: f32,
        spatial: bool,
        raw: &[u16],
    ) {
        let ab_base = *slot * w * h;
        let mut i = 0;
        for y in 0..h {
            let py = y as f32 + 0.5;
            for x in 0..w {
                let px = x as f32 + 0.5;
                let old = ab[ab_base + i];
                let new = raw[i];
                let pdc = corr[i];
                let cval = pdc.correct(new as f32);
                let min_d = minp[0] * px + minp[1] * py + minp[2] * cval + minp[3];
                let max_d = maxp[0] * px + maxp[1] * py + maxp[2] * cval + maxp[3];
                let s = &mut stats[i * 3..i * 3 + 3];
                if min_d >= 0.0 && max_d <= 0.0 && new != NO_READING {
                    ab[ab_base + i] = new;
                    let new = u64::from(new);
                    s[0] += 1;
                    s[1] += new;
                    s[2] += new * new;
                    if old != INVALID_SAMPLE {
                        let old = u64::from(old);
                        s[0] -= 1;
                        s[1] -= old;
                        s[2] -= old * old;
                    }
                }
                if s[0] >= mns && s[2] * s[0] <= mv * s[0] * s[0] + s[1] * s[1] {
                    let filtered = pdc.correct(s[1] as f32 / s[0] as f32);
                    if (filtered - valid[i]).abs() >= hyst {
                        valid[i] = filtered;
                    }
                }
                output[i] = valid[i];
                i += 1;
            }
        }
        *slot = (*slot + 1) % num_slots;
        if spatial && w >= 2 && h >= 2 {
            for _ in 0..2 {
                for x in 0..w {
                    let mut p = x;
                    let mut last = output[p];
                    output[p] = (output[p] * 2.0 + output[p + w]) / 3.0;
                    p += w;
                    for _ in 1..h - 1 {
                        let next_last = output[p];
                        output[p] = (last + output[p] * 2.0 + output[p + w]) * 0.25;
                        last = next_last;
                        p += w;
                    }
                    output[p] = (last + output[p] * 2.0) / 3.0;
                }
                for y in 0..h {
                    let mut p = y * w;
                    let mut last = output[p];
                    output[p] = (output[p] * 2.0 + output[p + 1]) / 3.0;
                    p += 1;
                    for _ in 1..w - 1 {
                        let next_last = output[p];
                        output[p] = (last + output[p] * 2.0 + output[p + 1]) * 0.25;
                        last = next_last;
                        p += 1;
                    }
                    output[p] = (last + output[p] * 2.0) / 3.0;
                }
            }
        }
    }

    fn check_bit_exact(
        w: usize,
        h: usize,
        settings: FilterSettings,
        corr: Vec<PixelCorrection>,
        proj: Mat4,
        base_plane: Plane,
        frames: Vec<Vec<u16>>,
    ) {
        let mut f = FrameFilter::for_sandbox(w, h, &settings, corr.clone(), &proj, &base_plane, (-10.0, 25.0));
        let n = w * h;
        let slots = settings.num_averaging_slots.max(1) as usize;
        let mut ab = vec![INVALID_SAMPLE; slots * n];
        let mut stats = vec![0u64; n * 3];
        let mut valid = f.valid.clone();
        let mut output = vec![0.0f32; n];
        let mut slot = 0usize;
        let full_corr = if corr.len() == n { corr } else { vec![PixelCorrection::IDENTITY; n] };
        let (minp, maxp) = (f.min_plane, f.max_plane);
        let mns = u64::from(settings.min_num_samples.min(settings.num_averaging_slots.max(1)));
        let mv = u64::from(settings.max_variance);
        for (fi, raw) in frames.iter().enumerate() {
            let got = f.process(raw);
            ref_process(w, h, slots, &mut slot, &mut ab, &mut stats, &mut valid, &mut output, &full_corr, minp, maxp, mns, mv, settings.hysteresis, settings.spatial_filter, raw);
            assert_eq!(got.len(), output.len());
            for i in 0..n {
                assert_eq!(got[i].to_bits(), output[i].to_bits(), "frame {fi} pixel {i}: got {} vs want {}", got[i], output[i]);
            }
        }
    }

    #[test]
    fn matches_reference_bit_for_bit_across_all_paths() {
        let (w, h) = (32, 24);
        let mut state = 12345u32;
        let mut next_u16 = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 16) as u16
        };
        let frames: Vec<Vec<u16>> = (0..40)
            .map(|fi| {
                (0..w * h)
                    .map(|i| match (i + fi) % 19 {
                        0 => NO_READING,
                        1 => 2047,
                        2 => 900,
                        _ => 900 + (next_u16() % 5),
                    })
                    .collect()
            })
            .collect();
        // Fast path: axis-aligned, no correction, compact u32 variance.
        check_bit_exact(w, h, FilterSettings::default(), vec![], ortho(), base(), frames.clone());
        // No spatial filter path.
        check_bit_exact(w, h, FilterSettings { spatial_filter: false, ..FilterSettings::default() }, vec![], ortho(), base(), frames.clone());
        // Compact u64 variance path (num_slots > 32).
        check_bit_exact(w, h, FilterSettings { num_averaging_slots: 40, ..FilterSettings::default() }, vec![], ortho(), base(), frames.clone());
        // Tilted plane + pixel correction path.
        let tilted = Plane { normal: [0.05, -0.03, 0.998], offset: -100.0 };
        let corr: Vec<PixelCorrection> = (0..w * h)
            .map(|i| PixelCorrection { scale: 1.0 + (i % 7) as f32 * 0.001, offset: (i % 5) as f32 * 0.05 })
            .collect();
        check_bit_exact(w, h, FilterSettings::default(), corr, ortho(), tilted, frames);
        // Empty range path.
        let mut f = filter(2, 2);
        f.set_valid_depth_interval(1000, 900);
        assert_eq!(f.process(&[950; 4]), &[1000.0; 4]);
    }

    #[test]
    fn filter_promotes_to_wide_for_high_raw_values() {
        let mut f = filter(2, 2);
        f.set_valid_depth_interval(0, 60000);
        for _ in 0..10 {
            f.process(&[50000, 1000, NO_READING, 60000]);
        }
        assert_eq!(f.process(&[50000, 1000, NO_READING, 60000]), &[50000.0, 1000.0, 1000.0, 60000.0]);
    }

    #[test]
    fn filter_thread_recycles_output_buffer() {
        let ft = FilterThread::start(filter(4, 4));
        let mut sink = ft.sink();
        let mut dst = Vec::new();
        sink(crate::depth::RawFrame { width: 4, height: 4, time: 0.0, data: vec![1000; 16] });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !ft.take_new_into(&mut dst) {
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        let ptr1 = dst.as_ptr();
        sink(crate::depth::RawFrame { width: 4, height: 4, time: 0.03, data: vec![900; 16] });
        while !ft.take_new_into(&mut dst) {
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        let ptr2 = dst.as_ptr();
        sink(crate::depth::RawFrame { width: 4, height: 4, time: 0.06, data: vec![900; 16] });
        while !ft.take_new_into(&mut dst) {
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert_eq!(dst.as_ptr(), ptr1, "expected buffer pointer to ping-pong without reallocating");
        assert_ne!(ptr1, ptr2);
    }
}
