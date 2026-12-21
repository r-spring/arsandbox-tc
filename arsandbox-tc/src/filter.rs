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

/// The synchronous filter: every input frame gives exactly one output frame.
pub struct FrameFilter {
    width: usize,
    height: usize,
    correction: Vec<PixelCorrection>,
    min_plane: [f32; 4],
    max_plane: [f32; 4],
    num_slots: usize,
    averaging: Vec<u16>,
    slot: usize,
    /// Per pixel: samples, their sum and the sum of their squares. 64 bits, where the C++ program's 32 wrap around
    /// from about 85 averaging slots (or a sensor with a wider range), and noise then passes as stable.
    stats: Vec<u64>,
    min_num_samples: u32,
    max_variance: u32,
    hysteresis: f32,
    spatial_filter: bool,
    valid: Vec<f32>,
    output: Vec<f32>,
}

fn plane_to_depth_image(projection: &Mat4, normal: [f64; 3], w: f64) -> [f64; 4] {
    transpose_multiply(projection, [normal[0], normal[1], normal[2], w])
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
        let n = width * height;
        let correction = if correction.len() == n { correction } else { vec![PixelCorrection::IDENTITY; n] };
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
        let mut f = FrameFilter {
            width,
            height,
            correction,
            min_plane: [0.0; 4],
            max_plane: [0.0; 4],
            num_slots: num_slots as usize,
            averaging: vec![INVALID_SAMPLE; num_slots as usize * n],
            slot: 0,
            stats: vec![0; n * 3],
            min_num_samples: num_slots.div_ceil(2),
            max_variance: 4,
            hysteresis: 0.1,
            spatial_filter: true,
            valid,
            output: vec![0.0; n],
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

    pub fn set_valid_depth_interval(&mut self, min: u32, max: u32) {
        self.min_plane = [0.0, 0.0, 1.0, -(min as f32) + 0.5];
        self.max_plane = [0.0, 0.0, 1.0, -(max as f32) - 0.5];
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
    }

    /// Enters one raw frame and returns the filtered frame (`FrameFilter::filterThreadMethod`, one iteration).
    pub fn process(&mut self, raw: &[u16]) -> &[f32] {
        let (w, h) = (self.width, self.height);
        assert_eq!(raw.len(), w * h, "raw frame size does not match the filter");
        let ab_base = self.slot * w * h;
        let (minp, maxp) = (self.min_plane, self.max_plane);
        let (mns, mv) = (u64::from(self.min_num_samples), u64::from(self.max_variance));
        let mut i = 0;
        for y in 0..h {
            let py = y as f32 + 0.5;
            for x in 0..w {
                let px = x as f32 + 0.5;
                let old = self.averaging[ab_base + i];
                let new = raw[i];
                let pdc = self.correction[i];
                let cval = pdc.correct(new as f32);
                let min_d = minp[0] * px + minp[1] * py + minp[2] * cval + minp[3];
                let max_d = maxp[0] * px + maxp[1] * py + maxp[2] * cval + maxp[3];
                let s = &mut self.stats[i * 3..i * 3 + 3];
                // NO_READING is the source's "nothing seen" (`depth::mark_no_reading`), whatever the planes say.
                // A reading out of range leaves the slot as it was: the last valid value is kept (retainValids).
                if min_d >= 0.0 && max_d <= 0.0 && new != NO_READING {
                    self.averaging[ab_base + i] = new;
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
                    if (filtered - self.valid[i]).abs() >= self.hysteresis {
                        self.valid[i] = filtered;
                    }
                }
                self.output[i] = self.valid[i];
                i += 1;
            }
        }
        self.slot += 1;
        if self.slot == self.num_slots {
            self.slot = 0;
        }
        if self.spatial_filter && w >= 2 && h >= 2 {
            let o = &mut self.output;
            for _pass in 0..2 {
                for x in 0..w {
                    let mut p = x;
                    let mut last = o[p];
                    o[p] = (o[p] * 2.0 + o[p + w]) / 3.0;
                    p += w;
                    for _ in 1..h - 1 {
                        let next_last = o[p];
                        o[p] = (last + o[p] * 2.0 + o[p + w]) * 0.25;
                        last = next_last;
                        p += w;
                    }
                    o[p] = (last + o[p] * 2.0) / 3.0;
                }
                for y in 0..h {
                    let mut p = y * w;
                    let mut last = o[p];
                    o[p] = (o[p] * 2.0 + o[p + 1]) / 3.0;
                    p += 1;
                    for _ in 1..w - 1 {
                        let next_last = o[p];
                        o[p] = (last + o[p] * 2.0 + o[p + 1]) * 0.25;
                        last = next_last;
                        p += 1;
                    }
                    o[p] = (last + o[p] * 2.0) / 3.0;
                }
            }
        }
        &self.output
    }
}

struct Shared {
    input: Option<Vec<u16>>,
    output: Option<Vec<f32>>,
    stop: bool,
}

/// The filter on its own thread: raw frames in, newest result out; latest value wins, frames may be skipped.
pub struct FilterThread {
    shared: Arc<(Mutex<Shared>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

impl FilterThread {
    pub fn start(mut filter: FrameFilter) -> FilterThread {
        let shared = Arc::new((Mutex::new(Shared { input: None, output: None, stop: false }), Condvar::new()));
        let s = shared.clone();
        let thread = std::thread::spawn(move || loop {
            let raw = {
                let mut g = s.0.lock().unwrap();
                while g.input.is_none() && !g.stop {
                    g = s.1.wait(g).unwrap();
                }
                if g.stop {
                    return;
                }
                g.input.take().unwrap()
            };
            let data = filter.process(&raw).to_vec();
            let mut g = s.0.lock().unwrap();
            g.output = Some(data);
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
}

impl Drop for FilterThread {
    fn drop(&mut self) {
        self.shared.0.lock().unwrap().stop = true;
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
}
