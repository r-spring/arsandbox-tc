// AR Sandbox TC: the synthetic depth source (part 1, camera).
// Copyright (C) 2026 the AR Sandbox TC authors. Port of SynthScene.h and SyntheticFrameSource.cpp from the C++ fork (branch tc-reference), with tools/synth-kinect.cpp as the test oracle, GPL 2 or later.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use crate::boxlayout::BoxLayout;
use crate::depth::{DepthSource, Intrinsics, LensDistortion, RawFrame};
use crate::geom::{Mat4, Plane};
use std::f64::consts::PI;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub const W: usize = 512;
pub const H: usize = 424;
pub const DEFAULT_SCENE: &str = "maui";

const ACTIVE_W: i32 = 512;
const ACTIVE_H: i32 = 384;
const ACTIVE_Y0: i32 = (H as i32 - ACTIVE_H) / 2;
const CAM_H: f64 = 100.0;
const BOX_W: f64 = 101.6;
const BOX_D: f64 = 76.2;
const SX: f64 = BOX_W / (ACTIVE_W - 1) as f64;
const SY: f64 = BOX_D / (ACTIVE_H - 1) as f64;
const CX: f64 = (W as f64) / 2.0;
const CY: f64 = (H as f64) / 2.0;
const INVALID_RAW_DEPTH: i32 = 2047;
const HIGH: f64 = 15.0;
const LOW: f64 = -10.0;
const MID_HI: f64 = 5.4;
const MID_LO: f64 = 0.0;

const NOISE_SEED: u32 = 2463534242;

/// C++ `std::max` on doubles: the first argument wins when neither is smaller (signed zero).
fn cmax(a: f64, b: f64) -> f64 {
    if a < b { b } else { a }
}

/// C++ `std::min` on doubles.
fn cmin(a: f64, b: f64) -> f64 {
    if b < a { b } else { a }
}

fn cmin3(a: f64, b: f64, c: f64) -> f64 {
    cmin(cmin(a, b), c)
}

fn hill_elevation(x: i32, _y: i32) -> f64 {
    const LAND_FRAC: f64 = 2.0 / 3.0;
    let t = (x as f64) / ((W as i32 - 1) as f64);
    let w_top = (HIGH - MID_HI) * 1.0;
    let w_mid = (MID_HI - MID_LO) * 2.0;
    let w_land = w_top + w_mid;
    let x_a = (w_top / w_land) * LAND_FRAC;
    let x_b = LAND_FRAC;
    if t < x_a {
        return HIGH + (MID_HI - HIGH) * (t / x_a);
    }
    if t < x_b {
        return MID_HI + (MID_LO - MID_HI) * ((t - x_a) / (x_b - x_a));
    }
    MID_LO + (LOW - MID_LO) * ((t - x_b) / (1.0 - x_b))
}

#[cfg(test)]
fn inside_synthetic_box(x: i32, y: i32) -> bool {
    x >= 0 && x < W as i32 && y >= ACTIVE_Y0 && y < ACTIVE_Y0 + ACTIVE_H
}

fn depth_pixel_x_to_cm(x: i32) -> f64 {
    ((x as f64) + 0.5 - CX) * SX
}

fn depth_pixel_y_to_cm(y: i32) -> f64 {
    ((y as f64) + 0.5 - CY) * SY
}

const SHORE_E: f64 = 8.0;
const SHELF_E: f64 = -8.0;
const RIDGE_E: f64 = 6.0;
const BASIN_E: f64 = -26.0;
const CHANNEL_E: f64 = -8.0;
const SHORE_X0: i32 = 0;
const SHORE_X1: i32 = 60;
const RIDGE_X0: i32 = 200;
const RIDGE_X1: i32 = 280;
const BASIN_X0: i32 = 340;
const CHANNEL_HALF: i32 = 28;
const DIG_START: f64 = 20.0;
const DIG_END: f64 = 30.0;

fn abyss_elevation(x: i32, y: i32, t: f64) -> f64 {
    let mut dig = (t - DIG_START) / (DIG_END - DIG_START);
    if dig < 0.0 {
        dig = 0.0;
    }
    if dig > 1.0 {
        dig = 1.0;
    }
    if x < SHORE_X1 {
        let s = ((x - SHORE_X0) as f64) / ((SHORE_X1 - SHORE_X0) as f64);
        return SHORE_E + (SHELF_E - SHORE_E) * s;
    }
    if x < RIDGE_X0 {
        return SHELF_E;
    }
    if x < RIDGE_X1 {
        if (y - (CY as i32)).abs() <= CHANNEL_HALF {
            return RIDGE_E + (CHANNEL_E - RIDGE_E) * dig;
        }
        return RIDGE_E;
    }
    if x < BASIN_X0 {
        let s = ((x - RIDGE_X1) as f64) / ((BASIN_X0 - RIDGE_X1) as f64);
        return SHELF_E + (BASIN_E - SHELF_E) * s;
    }
    BASIN_E
}

const ISL_FLOOR: f64 = -10.0;
const ISL_WALL_TOP: f64 = 14.0;
const ISL_WALL_CREST: f64 = 1.0;
const ISL_WALL_RAMP: f64 = 5.0;
const ISL_PEAK: f64 = 13.0;
const ISL_SHOULDER: f64 = 9.0;
const ISL_PEAK_RADIUS: f64 = 2.0;
const ISL_SHOULDER_RADIUS: f64 = 7.0;
const ISL_SIDE_RUN: f64 = 20.0;
const ISL_SIDE_SLOPE: f64 = (ISL_SHOULDER - ISL_FLOOR) / ISL_SIDE_RUN;
const ISL_ROUNDOUT_WIDTH: f64 = 6.0;

fn island_bump(xc: f64, yc: f64, icx: f64, icy: f64, peak: f64, rad: f64) -> f64 {
    let dx = xc - icx;
    let dy = yc - icy;
    (peak - ISL_FLOOR) * (-(dx * dx + dy * dy) / ((2.0 * rad) * rad)).exp()
}

fn smoother_step(x: f64) -> f64 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    x * x * x * (x * (x * 6.0 - 15.0) + 10.0)
}

fn hermite(t: f64, y0: f64, m0: f64, y1: f64, m1: f64) -> f64 {
    let t2 = t * t;
    let t3 = t2 * t;
    (2.0 * t3 - 3.0 * t2 + 1.0) * y0 + (t3 - 2.0 * t2 + t) * m0 + (-2.0 * t3 + 3.0 * t2) * y1 + (t3 - t2) * m1
}

fn island_elevation(xc: f64, yc: f64, icx: f64, icy: f64) -> f64 {
    let dx = xc - icx;
    let dy = yc - icy;
    let r = (dx * dx + dy * dy).sqrt();
    if r < ISL_PEAK_RADIUS {
        return ISL_PEAK;
    }
    if r < ISL_SHOULDER_RADIUS {
        let s = smoother_step((r - ISL_PEAK_RADIUS) / (ISL_SHOULDER_RADIUS - ISL_PEAK_RADIUS));
        return ISL_PEAK + (ISL_SHOULDER - ISL_PEAK) * s;
    }
    let floor_radius = ISL_SHOULDER_RADIUS + ISL_SIDE_RUN;
    let round_start = floor_radius - ISL_ROUNDOUT_WIDTH;
    if r < round_start {
        return ISL_SHOULDER - ISL_SIDE_SLOPE * (r - ISL_SHOULDER_RADIUS);
    }
    if r < floor_radius {
        let t = (r - round_start) / ISL_ROUNDOUT_WIDTH;
        let y0 = ISL_FLOOR + ISL_SIDE_SLOPE * ISL_ROUNDOUT_WIDTH;
        let m0 = -ISL_SIDE_SLOPE * ISL_ROUNDOUT_WIDTH;
        return hermite(t, y0, m0, ISL_FLOOR, 0.0);
    }
    ISL_FLOOR
}

fn perimeter_wall(xc: f64, yc: f64, floor_e: f64) -> f64 {
    let edge = cmin(BOX_W / 2.0 - xc.abs(), BOX_D / 2.0 - yc.abs());
    if edge >= ISL_WALL_CREST + ISL_WALL_RAMP {
        return -1e9;
    }
    if edge < ISL_WALL_CREST {
        return ISL_WALL_TOP;
    }
    let s = (edge - ISL_WALL_CREST) / ISL_WALL_RAMP;
    ISL_WALL_TOP + (floor_e - ISL_WALL_TOP) * s
}

fn islands_elevation(x: i32, y: i32) -> f64 {
    let xc = depth_pixel_x_to_cm(x);
    let yc = depth_pixel_y_to_cm(y);
    let mut e = ISL_FLOOR;
    e = cmax(e, island_elevation(xc, yc, -27.0, 12.0));
    e = cmax(e, island_elevation(xc, yc, 27.0, 12.0));
    e = cmax(e, island_elevation(xc, yc, 0.0, -19.0));
    cmax(e, perimeter_wall(xc, yc, ISL_FLOOR))
}

const VOL_FLOOR: f64 = -10.0;
const VOL_RIM_TOP: f64 = 20.0;
const VOL_CALDERA_E: f64 = 1.0;
const VOL_CALDERA_R: f64 = 6.0;
const VOL_RIM_R: f64 = 11.0;
const VOL_RIM_W: f64 = 2.0;
const VOL_BASE_R: f64 = 30.0;

fn volcano_elevation(x: i32, y: i32) -> f64 {
    let xc = depth_pixel_x_to_cm(x);
    let yc = depth_pixel_y_to_cm(y);
    let d = (xc * xc + yc * yc).sqrt();
    let e = if d < VOL_CALDERA_R {
        VOL_CALDERA_E
    } else if d < VOL_RIM_R {
        VOL_CALDERA_E + (VOL_RIM_TOP - VOL_CALDERA_E) * smoother_step((d - VOL_CALDERA_R) / (VOL_RIM_R - VOL_CALDERA_R))
    } else if d < VOL_RIM_R + VOL_RIM_W {
        VOL_RIM_TOP
    } else if d < VOL_BASE_R {
        VOL_RIM_TOP + (VOL_FLOOR - VOL_RIM_TOP) * smoother_step((d - VOL_RIM_R - VOL_RIM_W) / (VOL_BASE_R - VOL_RIM_R - VOL_RIM_W))
    } else {
        VOL_FLOOR
    };
    cmax(e, perimeter_wall(xc, yc, VOL_FLOOR))
}

fn lerp(a: f64, b: f64, s: f64) -> f64 {
    a + (b - a) * s
}

fn island_morph_elevation(x: i32, y: i32, p: f64) -> f64 {
    let xc = depth_pixel_x_to_cm(x);
    let yc = depth_pixel_y_to_cm(y);
    let ax_a = lerp(-24.0, -21.0, p);
    let ay_a = lerp(12.0, -2.0, p);
    let pk_a = lerp(7.0, 12.0, p);
    let r_a = lerp(9.0, 11.0, p);
    let ax_c = lerp(2.0, -14.0, p);
    let ay_c = lerp(-22.0, -6.0, p);
    let pk_c = lerp(6.0, 12.0, p);
    let r_c = lerp(8.0, 11.0, p);
    let ax_b = lerp(24.0, 22.0, p);
    let ay_b = lerp(12.0, 2.0, p);
    let pk_b = lerp(7.0, 13.0, p);
    let r_b = lerp(9.0, 13.0, p);
    let mut bump = 0.0;
    bump = cmax(bump, island_bump(xc, yc, ax_a, ay_a, pk_a, r_a));
    bump = cmax(bump, island_bump(xc, yc, ax_c, ay_c, pk_c, r_c));
    bump = cmax(bump, island_bump(xc, yc, ax_b, ay_b, pk_b, r_b));
    ISL_FLOOR + bump
}

const EGG_CELL_CM: f64 = BOX_W / 640.0;
const CRATER_DIP_CM: f64 = 4.0 * EGG_CELL_CM;
const CRATER_CONE_CM: f64 = 16.0 * EGG_CELL_CM;
const CRATER_LOCAL_PEAK: f64 = 18.0;
const CRATER_BROAD_PEAK: f64 = 6.0;
const CRATER_BROAD_RADIUS: f64 = 35.0;

fn crater_elevation(x: i32, y: i32) -> f64 {
    let xc = depth_pixel_x_to_cm(x);
    let yc = depth_pixel_y_to_cm(y);
    let d = (xc * xc + yc * yc).sqrt();
    let mut broad = CRATER_BROAD_PEAK * (1.0 - d / CRATER_BROAD_RADIUS);
    if broad < 0.0 {
        broad = 0.0;
    }
    let mut cone = CRATER_LOCAL_PEAK * (1.0 - d / CRATER_CONE_CM);
    if cone < 0.0 {
        cone = 0.0;
    }
    if d < CRATER_DIP_CM {
        cone -= 6.0 * (1.0 - d / CRATER_DIP_CM) + 4.5;
    }
    broad + cone
}

const TWIN_SEP_CM: f64 = 22.0;
const TWIN_RAD_CM: f64 = 7.0;
const TWIN_PEAK_A: f64 = 9.0;
const TWIN_PEAK_B: f64 = 8.6;

fn twin_peaks_elevation(x: i32, y: i32) -> f64 {
    let xc = depth_pixel_x_to_cm(x);
    let yc = depth_pixel_y_to_cm(y);
    let half = TWIN_SEP_CM * 0.5;
    let d_a = ((xc + half) * (xc + half) + yc * yc).sqrt();
    let d_b = ((xc - half) * (xc - half) + yc * yc).sqrt();
    let bump_a = TWIN_PEAK_A * (-(d_a * d_a) / ((2.0 * TWIN_RAD_CM) * TWIN_RAD_CM)).exp();
    let bump_b = TWIN_PEAK_B * (-(d_b * d_b) / ((2.0 * TWIN_RAD_CM) * TWIN_RAD_CM)).exp();
    if bump_a > bump_b { bump_a } else { bump_b }
}

fn flat_elevation(_x: i32, _y: i32) -> f64 {
    2.0
}

const DEEPPIT_RADIUS_CM: f64 = 8.0;
const DEEPPIT_DEPTH: f64 = -12.0;

fn deep_pit_elevation(x: i32, y: i32) -> f64 {
    let xc = depth_pixel_x_to_cm(x);
    let yc = depth_pixel_y_to_cm(y);
    let d = (xc * xc + yc * yc).sqrt();
    if d < DEEPPIT_RADIUS_CM { DEEPPIT_DEPTH * (1.0 - d / DEEPPIT_RADIUS_CM) } else { 0.0 }
}

/// C++ `unsigned` multiply-add wraps.
fn nat_hash(ix: i32, iy: i32, seed: i32) -> f64 {
    let mut h = (ix as u32).wrapping_mul(374761393);
    h = h.wrapping_add((iy as u32).wrapping_mul(668265263));
    h = h.wrapping_add((seed as u32).wrapping_mul(2246822519));
    h = (h ^ (h >> 13)).wrapping_mul(1274126177);
    h ^= h >> 16;
    ((h & 0xffff) as f64) / 65535.0 * 2.0 - 1.0
}

fn nat_value_noise(x: f64, y: f64, seed: i32) -> f64 {
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let fx = smoother_step(x - (ix as f64));
    let fy = smoother_step(y - (iy as f64));
    let a = nat_hash(ix, iy, seed);
    let b = nat_hash(ix + 1, iy, seed);
    let c = nat_hash(ix, iy + 1, seed);
    let d = nat_hash(ix + 1, iy + 1, seed);
    (a + (b - a) * fx) * (1.0 - fy) + (c + (d - c) * fx) * fy
}

fn nat_fbm(mut x: f64, mut y: f64, seed: i32) -> f64 {
    let mut sum = 0.0;
    let mut amp = 0.5;
    for o in 0..4 {
        sum += amp * nat_value_noise(x, y, seed + o * 101);
        amp *= 0.5;
        x *= 2.03;
        y *= 2.03;
    }
    sum / 0.9375
}

const SAND_MAX_SLOPE_DEG: f64 = 30.0;
const MAUI_LON0: f64 = -156.335;
const MAUI_LAT0: f64 = 20.80;
const MAUI_SCALE: f64 = 1.05;

#[derive(Clone, Copy)]
struct MauiPt {
    x: f64,
    y: f64,
}

fn maui_cm(lon: f64, lat: f64) -> MauiPt {
    MauiPt { x: (lon - MAUI_LON0) * 104.1 * MAUI_SCALE, y: (lat - MAUI_LAT0) * 110.7 * MAUI_SCALE }
}

const MAUI_COAST: [[f64; 2]; 49] = [
    [-156.590, 21.030],
    [-156.560, 21.015],
    [-156.545, 21.005],
    [-156.520, 20.975],
    [-156.500, 20.945],
    [-156.488, 20.915],
    [-156.478, 20.898],
    [-156.465, 20.893],
    [-156.440, 20.903],
    [-156.410, 20.910],
    [-156.380, 20.915],
    [-156.355, 20.935],
    [-156.330, 20.938],
    [-156.290, 20.932],
    [-156.230, 20.912],
    [-156.185, 20.885],
    [-156.150, 20.868],
    [-156.100, 20.835],
    [-156.050, 20.805],
    [-156.020, 20.790],
    [-155.985, 20.760],
    [-155.983, 20.720],
    [-156.020, 20.690],
    [-156.070, 20.660],
    [-156.130, 20.635],
    [-156.180, 20.620],
    [-156.230, 20.600],
    [-156.300, 20.585],
    [-156.370, 20.583],
    [-156.415, 20.583],
    [-156.425, 20.598],
    [-156.445, 20.628],
    [-156.447, 20.665],
    [-156.445, 20.700],
    [-156.452, 20.740],
    [-156.460, 20.770],
    [-156.480, 20.790],
    [-156.510, 20.792],
    [-156.528, 20.778],
    [-156.550, 20.785],
    [-156.590, 20.795],
    [-156.625, 20.810],
    [-156.660, 20.840],
    [-156.680, 20.872],
    [-156.690, 20.910],
    [-156.695, 20.930],
    [-156.685, 20.965],
    [-156.670, 20.995],
    [-156.640, 21.015],
];

fn segment_distance(x: f64, y: f64, a: MauiPt, b: MauiPt, mut along: Option<&mut f64>) -> f64 {
    let ex = b.x - a.x;
    let ey = b.y - a.y;
    let t = cmax(0.0, cmin(1.0, ((x - a.x) * ex + (y - a.y) * ey) / (ex * ex + ey * ey)));
    if let Some(slot) = along.as_mut() {
        **slot = t;
    }
    (x - a.x - t * ex).hypot(y - a.y - t * ey)
}

/// C++ function-local static: the Chaikin coast is built once.
fn maui_coast() -> &'static [MauiPt] {
    static POLY: OnceLock<Vec<MauiPt>> = OnceLock::new();
    POLY.get_or_init(|| {
        let mut poly: Vec<MauiPt> = MAUI_COAST.iter().map(|c| maui_cm(c[0], c[1])).collect();
        for _pass in 0..3 {
            let mut next = Vec::with_capacity(poly.len() * 2);
            for i in 0..poly.len() {
                let a = poly[i];
                let b = poly[(i + 1) % poly.len()];
                next.push(MauiPt { x: 0.75 * a.x + 0.25 * b.x, y: 0.75 * a.y + 0.25 * b.y });
                next.push(MauiPt { x: 0.25 * a.x + 0.75 * b.x, y: 0.25 * a.y + 0.75 * b.y });
            }
            poly = next;
        }
        poly
    })
}

fn maui_coast_distance(x: f64, y: f64) -> f64 {
    let poly = maui_coast();
    let mut best = 1e9;
    let mut inside = false;
    let mut j = poly.len() - 1;
    for i in 0..poly.len() {
        let a = poly[j];
        let b = poly[i];
        if (a.y > y) != (b.y > y) && x < a.x + (y - a.y) * (b.x - a.x) / (b.y - a.y) {
            inside = !inside;
        }
        best = cmin(best, segment_distance(x, y, a, b, None));
        j = i;
    }
    if inside { best } else { -best }
}

fn maui_trench(x: f64, y: f64, a: MauiPt, b: MauiPt, half_width: f64) -> f64 {
    let mut along = 0.0;
    let d = segment_distance(x, y, a, b, Some(&mut along));
    (1.0 - smoother_step(d / half_width)) * (1.0 - smoother_step((along - 0.6) / 0.4))
}

fn maui_gulch(x: f64, y: f64, s: MauiPt, seed: i32) -> f64 {
    let a = (y - s.y).atan2(x - s.x);
    let r = (x - s.x).hypot(y - s.y);
    let n = nat_fbm(a.cos() * 3.5, a.sin() * 3.5 + r / 16.0, seed);
    1.0 - smoother_step(n.abs() / 0.22)
}

fn maui_rift(x: f64, y: f64, a: MauiPt, b: MauiPt, lambda: f64) -> f64 {
    let mut along = 0.0;
    let d = segment_distance(x, y, a, b, Some(&mut along));
    d + lambda * along * (b.x - a.x).hypot(b.y - a.y)
}

struct MauiPts {
    m: MauiPt,
    sh: MauiPt,
    sh_east: MauiPt,
    sw: MauiPt,
    sw_north: MauiPt,
    rift_a: MauiPt,
    rift_b: MauiPt,
    trench1_a: MauiPt,
    trench1_b: MauiPt,
    trench2_a: MauiPt,
    trench2_b: MauiPt,
    caldera: MauiPt,
    west_trench_a: MauiPt,
    west_trench_b: MauiPt,
}

fn maui_pts() -> &'static MauiPts {
    static PTS: OnceLock<MauiPts> = OnceLock::new();
    PTS.get_or_init(|| MauiPts {
        m: maui_cm(-156.496, 20.633),
        sh: maui_cm(-156.253, 20.709),
        sh_east: maui_cm(-156.135, 20.714),
        sw: maui_cm(-156.592, 20.872),
        sw_north: maui_cm(-156.566, 20.945),
        rift_a: maui_cm(-156.420, 20.612),
        rift_b: maui_cm(-156.012, 20.748),
        trench1_a: maui_cm(-156.165, 20.722),
        trench1_b: maui_cm(-156.150, 20.862),
        trench2_a: maui_cm(-156.140, 20.700),
        trench2_b: maui_cm(-156.128, 20.642),
        caldera: maui_cm(-156.190, 20.713),
        west_trench_a: maui_cm(-156.568, 20.886),
        west_trench_b: maui_cm(-156.500, 20.889),
    })
}

fn maui_raw(x: f64, y: f64, pts: &MauiPts) -> f64 {
    let d = maui_coast_distance(x + 0.7 * nat_fbm(x / 6.0, y / 6.0, 61), y + 0.7 * nat_fbm(x / 6.0 + 9.1, y / 6.0 + 3.7, 67));
    if d < 0.0 {
        let out = -d;
        let deep = smoother_step((0.6 * x + 0.8 * y + 18.0) / 45.0);
        let mut e = -(3.0 + 6.5 * deep) * smoother_step(out / (8.0 + 10.0 * deep));
        e += 0.3 * smoother_step(out / 5.0) * nat_fbm(x / 14.0, y / 14.0, 71);
        let m = pts.m;
        let mr = (x - m.x).hypot(y - m.y);
        let ma = (y - m.y).atan2(x - m.x);
        let open = smoother_step(((ma - 0.8).cos() - 0.35) / 0.4);
        let rim = 1.0 - smoother_step((mr - 1.6).abs() / 1.0);
        return cmax(e, e + (0.9 - e) * rim * (1.0 - open));
    }

    let rh = cmin3(
        segment_distance(x, y, pts.sh, pts.sh_east, None),
        maui_rift(x, y, pts.sh, pts.rift_a, 0.55),
        maui_rift(x, y, pts.sh_east, pts.rift_b, 0.55),
    );
    let rw = segment_distance(x, y, pts.sw, pts.sw_north, None);
    let th = d / (d + rh);
    let tw = d / (d + rw);

    let ah = (y - pts.sh.y).atan2(x - pts.sh.x);
    let windward = smoother_step((0.45 * ah.cos() + 0.9 * ah.sin() + 0.2) / 0.9);
    let mut eh = 6.6 * th.powf(1.2);
    eh *= 1.0 - (0.03 + 0.16 * windward) * maui_gulch(x, y, pts.sh, 73) * 4.0 * th * (1.0 - th);
    eh *= 1.0 - 0.28 * maui_trench(x, y, pts.trench1_a, pts.trench1_b, 4.0 * MAUI_SCALE);
    eh *= 1.0 - 0.28 * maui_trench(x, y, pts.trench2_a, pts.trench2_b, 3.5 * MAUI_SCALE);
    let q = ((x - pts.caldera.x) / (5.5 * MAUI_SCALE)).hypot((y - pts.caldera.y) / (2.6 * MAUI_SCALE));
    eh -= 0.8 * (1.0 - smoother_step(q));

    let mut ew = 4.0 * tw.powf(1.15);
    ew *= 1.0 - 0.25 * maui_gulch(x, y, pts.sw, 79) * 4.0 * tw * (1.0 - tw);
    ew *= 1.0 - 0.35 * maui_trench(x, y, pts.west_trench_a, pts.west_trench_b, 3.0 * MAUI_SCALE);

    cmax(eh, ew) + 0.15 * smoother_step(d / 0.6)
}

fn maui_cut_to_slope(v: &mut [f64], w: i32, h: i32, k: f64) {
    const OFF: [[i32; 2]; 8] = [[-1, 0], [-1, -1], [0, -1], [1, -1], [-1, -2], [1, -2], [-2, -1], [2, -1]];
    let mut step = [0.0; 8];
    for j in 0..8 {
        step[j] = k * ((OFF[j][0] as f64) * SX).hypot((OFF[j][1] as f64) * SY);
    }
    let wh = w * h;
    let mut changed = true;
    while changed {
        changed = false;
        for dir in 0..2 {
            for i in 0..wh {
                let idx = if dir == 0 { i } else { wh - 1 - i };
                let x = idx % w;
                let y = idx / w;
                let s = if dir == 0 { 1 } else { -1 };
                let mut best = v[idx as usize];
                for j in 0..8 {
                    let nx = x + s * OFF[j][0];
                    let ny = y + s * OFF[j][1];
                    if nx >= 0 && nx < w && ny >= 0 && ny < h {
                        best = cmin(best, v[(ny * w + nx) as usize] + step[j]);
                    }
                }
                if best < v[idx as usize] - 1e-9 {
                    v[idx as usize] = best;
                    changed = true;
                }
            }
        }
    }
}

/// C++ `std::max(0, std::min(limit, v))` on ints.
fn clamp_px(v: i32, limit: i32) -> i32 {
    let m = if v < limit { v } else { limit };
    if 0 < m { m } else { 0 }
}

fn build_maui() -> Vec<f64> {
    let w = W as i32;
    let h = ACTIVE_H;
    let n = (w as usize) * (h as usize);
    let mut land = vec![0.0; n];
    let mut sea = vec![0.0; n];
    let pts = maui_pts();
    for y in 0..h {
        let yc = depth_pixel_y_to_cm(y + ACTIVE_Y0);
        let row = (y as usize) * (w as usize);
        for x in 0..w {
            let e = maui_raw(depth_pixel_x_to_cm(x), yc, pts);
            let i = row + (x as usize);
            land[i] = cmax(e, 0.0);
            sea[i] = -cmin(e, 0.0);
        }
    }
    // The C++ fprintf and exit(1) check the slope after this; they do not change the grid.
    let k = ((SAND_MAX_SLOPE_DEG * PI) / 180.0).tan() / 1.0275;
    maui_cut_to_slope(&mut land, w, h, k);
    maui_cut_to_slope(&mut sea, w, h, k);

    let mut elev = vec![0.0; n];
    for i in 0..n {
        elev[i] = land[i] - sea[i];
    }
    let mut kern = [0.0; 19];
    let mut ksum = 0.0;
    for i in -9..=9 {
        // `-i*i/18.0` is an int product, negated, then divided as a double.
        let v = ((-(i * i)) as f64) / 18.0;
        kern[(i + 9) as usize] = v.exp();
        ksum += kern[(i + 9) as usize];
    }
    let mut tmp = vec![0.0; n];
    let wu = w as usize;
    let hu = h as usize;
    // Horizontal pass: interior columns avoid clamp_px.
    for y in 0..hu {
        let src = &elev[y * wu..(y + 1) * wu];
        let dst = &mut tmp[y * wu..(y + 1) * wu];
        for x in 0..9 {
            let mut s = 0.0;
            for i in -9..=9 {
                s += kern[(i + 9) as usize] * src[clamp_px(x as i32 + i, w - 1) as usize];
            }
            dst[x] = s / ksum;
        }
        for x in 9..wu - 9 {
            let mut s = 0.0;
            for (k, &wgt) in kern.iter().enumerate() {
                s += wgt * src[x - 9 + k];
            }
            dst[x] = s / ksum;
        }
        for x in wu - 9..wu {
            let mut s = 0.0;
            for i in -9..=9 {
                s += kern[(i + 9) as usize] * src[clamp_px(x as i32 + i, w - 1) as usize];
            }
            dst[x] = s / ksum;
        }
    }
    std::mem::swap(&mut elev, &mut tmp);
    // Vertical pass: interior rows avoid clamp_px.
    for y in 0..hu {
        let dst = &mut tmp[y * wu..(y + 1) * wu];
        if y >= 9 && y < hu - 9 {
            for (x, out) in dst.iter_mut().enumerate() {
                let mut s = 0.0;
                for (k, &wgt) in kern.iter().enumerate() {
                    s += wgt * elev[(y - 9 + k) * wu + x];
                }
                *out = s / ksum;
            }
        } else {
            for (x, out) in dst.iter_mut().enumerate() {
                let mut s = 0.0;
                for i in -9..=9 {
                    let yy = clamp_px(y as i32 + i, h - 1) as usize;
                    s += kern[(i + 9) as usize] * elev[yy * wu + x];
                }
                *out = s / ksum;
            }
        }
    }
    std::mem::swap(&mut elev, &mut tmp);
    elev
}

fn maui_grid() -> &'static [f64] {
    static GRID: OnceLock<Vec<f64>> = OnceLock::new();
    GRID.get_or_init(build_maui)
}

fn maui_elevation(x: i32, y: i32) -> f64 {
    let grid = maui_grid();
    let i = ((y - ACTIVE_Y0) as usize) * W + (x as usize);
    cmax(grid[i], perimeter_wall(depth_pixel_x_to_cm(x), depth_pixel_y_to_cm(y), -10.0))
}

fn maui2_smax(a: f64, b: f64, k: f64) -> f64 {
    let h = cmax(k - (a - b).abs(), 0.0) / k;
    cmax(a, b) + h * h * k * 0.25
}

fn maui2_smin(a: f64, b: f64, k: f64) -> f64 {
    -maui2_smax(-a, -b, k)
}

fn maui2_seg_dist(px: f64, py: f64, ax: f64, ay: f64, bx: f64, by: f64, t: &mut f64) -> f64 {
    let dx = bx - ax;
    let dy = by - ay;
    *t = cmax(0.0, cmin(1.0, ((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy)));
    let ex = px - (ax + *t * dx);
    let ey = py - (ay + *t * dy);
    (ex * ex + ey * ey).sqrt()
}

struct Maui2Volcano {
    cx: f64,
    cy: f64,
    peak: f64,
    concave: f64,
    coast: [f64; 24],
}

const HALEAKALA: Maui2Volcano = Maui2Volcano {
    cx: 12.0,
    cy: -4.0,
    peak: 11.0,
    concave: 0.25,
    coast: [
        25.0, 22.0, 18.0, 15.0, 14.0, 12.5, 11.5, 12.0, 13.0, 15.5, 19.0, 18.5, 18.0, 18.5, 19.5, 23.0, 18.5, 16.0, 14.5, 14.5, 15.0, 17.0,
        20.0, 23.0,
    ],
};

const WEST_MAUI: Maui2Volcano = Maui2Volcano {
    cx: -26.5,
    cy: 7.0,
    peak: 7.0,
    concave: 0.35,
    coast: [
        9.0, 9.3, 9.8, 10.5, 11.3, 12.0, 12.3, 12.0, 11.8, 11.3, 10.5, 10.0, 10.0, 10.5, 11.5, 12.5, 13.0, 12.5, 12.0, 11.2, 10.3, 9.5, 9.0,
        9.0,
    ],
};

fn maui2_volcano_height(xc: f64, yc: f64, v: &Maui2Volcano) -> f64 {
    let dx = xc - v.cx;
    let dy = yc - v.cy;
    let mut a = (dy.atan2(dx) * 12.0) / PI;
    if a < 0.0 {
        a += 24.0;
    }
    let i1 = (a as i32) % 24;
    let f = a - a.floor();
    let p0 = v.coast[((i1 + 23) % 24) as usize];
    let p1 = v.coast[i1 as usize];
    let p2 = v.coast[((i1 + 1) % 24) as usize];
    let p3 = v.coast[((i1 + 2) % 24) as usize];
    let radius = p1 + 0.5 * f * (p2 - p0 + f * (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3 + f * (3.0 * (p1 - p2) + p3 - p0)));
    let r = (dx * dx + dy * dy).sqrt() / radius;
    let c = v.concave;
    let g = if r <= 1.0 {
        (1.0 - r) * (1.0 + c * (1.0 - r)) / (1.0 + c)
    } else {
        -(r - 1.0) / (1.0 + c) - 4.0 * (r - 1.0) * (r - 1.0)
    };
    v.peak * g
}

fn maui2_carve(h: f64, xc: f64, yc: f64, ax: f64, ay: f64, bx: f64, by: f64, fa: f64, fb: f64, half_width: f64, wall_slope: f64) -> f64 {
    let mut t = 0.0;
    let d = maui2_seg_dist(xc, yc, ax, ay, bx, by, &mut t);
    let floor_e = fa + (fb - fa) * t;
    maui2_smin(h, floor_e + wall_slope * cmax(0.0, d - half_width), 0.5)
}

const WM_VALLEYS: [[f64; 4]; 9] = [
    [-25.0, 6.5, -16.5, 5.5],
    [-25.0, 9.0, -18.0, 14.0],
    [-26.0, 10.0, -24.0, 18.5],
    [-28.0, 9.5, -31.5, 17.0],
    [-29.0, 7.5, -37.5, 9.0],
    [-29.0, 5.0, -36.5, 0.0],
    [-28.0, 3.5, -33.0, -4.5],
    [-26.5, 3.0, -27.5, -5.5],
    [-25.0, 4.0, -19.5, -2.5],
];

struct Maui2Consts {
    gullies: [[f64; 5]; 7], // ax, ay, bx, by, h_a - 0.8
    cones: [[f64; 2]; 4],   // cxc, cyc
    ca: f64,
    sa: f64,
}

fn maui2_consts() -> &'static Maui2Consts {
    static C: OnceLock<Maui2Consts> = OnceLock::new();
    C.get_or_init(|| {
        let gullies = std::array::from_fn(|g| {
            let ang = (-10.0 + (g as f64) * 16.0) * PI / 180.0;
            let ang_u = if ang < 0.0 { ang + 2.0 * PI } else { ang };
            let coast_i = (((ang_u * 12.0) / PI).floor() as i32) % 24;
            let r0 = 6.0;
            let r1 = HALEAKALA.coast[coast_i as usize] + 0.5;
            let ax = 12.0 + r0 * ang.cos();
            let ay = -4.0 + r0 * ang.sin();
            let bx = 12.0 + r1 * ang.cos();
            let by = -4.0 + r1 * ang.sin();
            let h_a = maui2_volcano_height(ax, ay, &HALEAKALA);
            [ax, ay, bx, by, h_a - 0.8]
        });
        let cones = std::array::from_fn(|c| {
            let s = 0.25 + 0.17 * (c as f64);
            [12.0 + s * (-16.5), -4.0 + s * (-16.5)]
        });
        Maui2Consts { gullies, cones, ca: 0.35_f64.cos(), sa: 0.35_f64.sin() }
    })
}

fn maui2_elevation(x: i32, y: i32) -> f64 {
    let mc = maui2_consts();
    let x0 = depth_pixel_x_to_cm(x);
    let y0 = depth_pixel_y_to_cm(y);
    let xc = x0 + 1.1 * nat_fbm(x0 / 8.0, y0 / 8.0, 71);
    let yc = y0 + 1.1 * nat_fbm(x0 / 8.0 + 19.1, y0 / 8.0 + 7.7, 71);

    let mut h = maui2_volcano_height(xc, yc, &HALEAKALA);
    h = maui2_smax(h, maui2_volcano_height(xc, yc, &WEST_MAUI), 1.5);

    let mut t = 0.0;
    let di = maui2_seg_dist(xc, yc, -20.0, 0.8, -5.0, -0.5, &mut t);
    h = maui2_smax(h, 1.3 - 0.9 * cmax(0.0, di - 4.3), 1.0);
    let bk = ((xc + 12.0) * (xc + 12.0) + (yc - 8.8) * (yc - 8.8)).sqrt();
    h = maui2_smin(h, -1.0 + 0.7 * cmax(0.0, bk - 2.6), 0.8);
    let bm = ((xc + 15.0) * (xc + 15.0) + (yc + 6.8) * (yc + 6.8)).sqrt();
    h = maui2_smin(h, -1.0 + 0.7 * cmax(0.0, bm - 3.0), 0.8);

    for (vi, v) in WM_VALLEYS.iter().enumerate() {
        let head = if vi == 0 { 2.2 } else { 3.2 };
        let half = if vi == 0 { 0.9 } else { 0.5 };
        h = maui2_carve(h, xc, yc, v[0], v[1], v[2], v[3], head, -0.1, half, 1.3);
    }

    let ex = (xc - 15.0) / 5.5;
    let ey = (yc + 4.3) / 2.1;
    let er = (ex * ex + ey * ey).sqrt();
    h = maui2_smin(h, 6.5 + 3.5 * cmax(0.0, er - 1.0), 0.6);
    h = maui2_carve(h, xc, yc, 15.5, -2.5, 18.5, 8.0, 6.5, -0.4, 1.3, 0.9);
    h = maui2_carve(h, xc, yc, 17.5, -6.0, 21.5, -17.5, 6.5, -0.4, 1.2, 0.9);
    for g in &mc.gullies {
        h = maui2_carve(h, xc, yc, g[0], g[1], g[2], g[3], g[4], -0.3, 0.25, 1.0);
    }
    for c in &mc.cones {
        let d = ((xc - c[0]) * (xc - c[0]) + (yc - c[1]) * (yc - c[1])).sqrt();
        h += 0.7 * cmax(0.0, 1.0 - d / 1.3);
    }

    {
        let kx = xc + 19.0;
        let ky = yc + 27.5;
        let u = (kx * mc.ca + ky * mc.sa) / 8.5;
        let v = (-kx * mc.sa + ky * mc.ca) / 4.2;
        let r = (u * u + v * v).sqrt();
        let kh = if r <= 1.0 {
            2.4 * (1.0 - r) * (1.0 + 0.6 * (1.0 - r)) / 1.6
        } else {
            -2.4 * ((r - 1.0) / 1.6 + 4.0 * (r - 1.0) * (r - 1.0))
        };
        h = maui2_smax(h, kh, 1.0);
    }

    {
        let mx = x0 + 8.5;
        let my = y0 + 21.5;
        let d = ((mx * mx + my * my).sqrt() - 1.1).abs();
        let open = cmax(0.0, my.atan2(mx).sin() * -1.0);
        let rim = 0.9 - 1.4 * d - 2.5 * open * open;
        h = maui2_smax(h, rim, 0.3);
    }

    let mut e = maui2_smax(h, -10.0, 2.0);
    e += 0.35 * cmin(cmax(e, 0.0) / 8.0, 1.0) * nat_fbm(x0 / 3.5, y0 / 3.5, 97);
    cmax(e, perimeter_wall(x0, y0, -10.0))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scene {
    Ramp,
    Abyss,
    Islands,
    IslandMorph,
    Volcano,
    Crater,
    TwinPeaks,
    Flat,
    DeepPit,
    Maui,
    Maui2,
}

const SCENE_NAMES: [&str; 11] =
    ["ramp", "abyss", "islands", "islandmorph", "volcano", "crater", "twinpeaks", "flat", "deeppit", "maui", "maui2"];

const SCENE_BY_INDEX: [Scene; 11] = [
    Scene::Ramp,
    Scene::Abyss,
    Scene::Islands,
    Scene::IslandMorph,
    Scene::Volcano,
    Scene::Crater,
    Scene::TwinPeaks,
    Scene::Flat,
    Scene::DeepPit,
    Scene::Maui,
    Scene::Maui2,
];

/// Exact match on the name, as strcmp. "natural" is an alias for Maui. None if unknown.
pub fn scene_from_name(name: &str) -> Option<Scene> {
    if name == "natural" {
        return Some(Scene::Maui);
    }
    SCENE_NAMES.iter().position(|&n| n == name).map(|i| SCENE_BY_INDEX[i])
}

fn scene_elevation(scene: Scene, x: i32, y: i32, t: f64, morph: f64) -> f64 {
    match scene {
        Scene::Abyss => abyss_elevation(x, y, t),
        Scene::Islands => islands_elevation(x, y),
        Scene::IslandMorph => island_morph_elevation(x, y, morph),
        Scene::Volcano => volcano_elevation(x, y),
        Scene::Crater => crater_elevation(x, y),
        Scene::TwinPeaks => twin_peaks_elevation(x, y),
        Scene::Flat => flat_elevation(x, y),
        Scene::DeepPit => deep_pit_elevation(x, y),
        Scene::Maui => maui_elevation(x, y),
        Scene::Maui2 => maui2_elevation(x, y),
        Scene::Ramp => hill_elevation(x, y),
    }
}

fn raw_depth(elevation: f64) -> i32 {
    ((CAM_H - elevation) * 10.0 + 0.5) as i32
}

fn depth_projection_matrix() -> Mat4 {
    let mut m = [[0.0; 4]; 4];
    m[0][0] = SX;
    m[0][3] = -CX * SX;
    m[1][1] = SY;
    m[1][3] = -CY * SY;
    m[2][2] = -0.1;
    m[3][3] = 1.0;
    m
}

fn synthetic_box_layout() -> BoxLayout {
    let x_l = depth_pixel_x_to_cm(0);
    let x_r = depth_pixel_x_to_cm(W as i32 - 1);
    let y_lo = depth_pixel_y_to_cm(ACTIVE_Y0);
    let y_hi = depth_pixel_y_to_cm(ACTIVE_Y0 + ACTIVE_H - 1);
    let z = -CAM_H;
    BoxLayout {
        base_plane: Plane { normal: [0.0, 0.0, 1.0], offset: -CAM_H },
        corners: [[x_l, y_lo, z], [x_r, y_lo, z], [x_l, y_hi, z], [x_r, y_hi, z]],
    }
}

/// One xorshift stream for the whole recording. Pixels at or past 2047 do not step it.
fn noise_step(rv0: i32, seed: &mut u32) -> u16 {
    if rv0 >= INVALID_RAW_DEPTH {
        return INVALID_RAW_DEPTH as u16;
    }
    *seed ^= *seed << 13;
    *seed ^= *seed >> 17;
    *seed ^= *seed << 5;
    let mut rv = rv0;
    if (*seed & 0x3f) == 0 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 17;
        *seed ^= *seed << 5;
        rv += (*seed % 9) as i32 - 4;
    }
    rv.clamp(1, 2046) as u16
}

fn apply_sensor_noise(base: &[i32], seed: &mut u32) -> Vec<u16> {
    let mut out = Vec::with_capacity(base.len());
    out.extend(base.iter().map(|&rv0| noise_step(rv0, seed)));
    out
}

fn apply_sensor_noise_into(base: &[i32], seed: &mut u32, out: &mut Vec<u16>) {
    if out.len() != base.len() {
        out.resize(base.len(), 0);
    }
    for (&rv0, dst) in base.iter().zip(out.iter_mut()) {
        *dst = noise_step(rv0, seed);
    }
}

fn abyss_dig(t: f64) -> f64 {
    ((t - DIG_START) / (DIG_END - DIG_START)).clamp(0.0, 1.0)
}

fn morph_factor(t: f64) -> f64 {
    let mut tri = (t % 120.0) / 60.0;
    if tri > 1.0 {
        tri = 2.0 - tri;
    }
    tri * tri * (3.0 - 2.0 * tri)
}

/// Pure and deterministic. The same code the streaming thread uses.
pub struct SceneGenerator {
    scene: Scene,
    changing: bool,
    frame: u64,
    last_abyss_dig: f64,
    base: Vec<i32>,
    seed: u32,
}

impl SceneGenerator {
    /// Builds the terrain at t = 0 (SyntheticFrameSource's fillBase(0.0)).
    pub fn new(scene: Scene) -> SceneGenerator {
        let mut gen = SceneGenerator {
            scene,
            changing: matches!(scene, Scene::Abyss | Scene::IslandMorph),
            frame: 0,
            last_abyss_dig: abyss_dig(0.0),
            base: vec![INVALID_RAW_DEPTH; W * H],
            seed: NOISE_SEED,
        };
        gen.fill_base(0.0);
        gen
    }

    fn fill_base(&mut self, t: f64) {
        let morph = morph_factor(t);
        for y in ACTIVE_Y0..ACTIVE_Y0 + ACTIVE_H {
            let row = (y as usize) * W;
            for x in 0..W as i32 {
                self.base[row + (x as usize)] = raw_depth(scene_elevation(self.scene, x, y, t, morph));
            }
        }
    }

    fn update_base(&mut self, t: f64) {
        if self.scene == Scene::Abyss {
            let dig = abyss_dig(t);
            if dig == self.last_abyss_dig {
                return;
            }
            self.last_abyss_dig = dig;
            let raw = raw_depth(RIDGE_E + (CHANNEL_E - RIDGE_E) * dig);
            let y0 = (CY as i32 - CHANNEL_HALF).max(ACTIVE_Y0);
            let y1 = (CY as i32 + CHANNEL_HALF).min(ACTIVE_Y0 + ACTIVE_H - 1);
            for y in y0..=y1 {
                let row = (y as usize) * W;
                self.base[row + RIDGE_X0 as usize..row + RIDGE_X1 as usize].fill(raw);
            }
            return;
        }
        self.fill_base(t);
    }

    /// Frame f = 0, 1, 2, ... (t = f / 30 s), W*H values, row 0 first.
    pub fn next_frame(&mut self) -> Vec<u16> {
        let f = self.frame;
        let t = (f as f64) / 30.0;
        if self.changing && f != 0 && f % 4 == 0 {
            self.update_base(t);
        }
        let frame = apply_sensor_noise(&self.base, &mut self.seed);
        self.frame += 1;
        frame
    }

    /// Same as `next_frame`, reusing `out`'s allocation.
    pub fn next_frame_into(&mut self, out: &mut Vec<u16>) {
        let f = self.frame;
        let t = (f as f64) / 30.0;
        if self.changing && f != 0 && f % 4 == 0 {
            self.update_base(t);
        }
        apply_sensor_noise_into(&self.base, &mut self.seed, out);
        self.frame += 1;
    }
}

pub struct SyntheticSource {
    scene: Scene,
    running: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl SyntheticSource {
    /// Err for an unknown scene name, e.g. `unknown synthetic scene "x"`.
    pub fn new(name: &str) -> Result<SyntheticSource, String> {
        let scene = scene_from_name(name).ok_or_else(|| format!("unknown synthetic scene \"{name}\""))?;
        Ok(SyntheticSource { scene, running: Arc::new(AtomicBool::new(false)), thread: None })
    }
}

fn stream_frames(scene: Scene, running: Arc<AtomicBool>, mut sink: Box<dyn FnMut(RawFrame) + Send>) {
    let mut gen = SceneGenerator::new(scene);
    let start = Instant::now();
    let mut f = 0u64;
    while running.load(Ordering::Acquire) {
        let data = gen.next_frame();
        sink(RawFrame { width: W, height: H, time: (f as f64) / 30.0, data });
        f += 1;
        let deadline = start + Duration::from_secs_f64((f as f64) / 30.0);
        if let Some(rest) = deadline.checked_duration_since(Instant::now()) {
            std::thread::sleep(rest);
        }
    }
}

impl DepthSource for SyntheticSource {
    fn size(&self) -> (usize, usize) {
        (W, H)
    }

    fn intrinsics(&self) -> Intrinsics {
        Intrinsics { depth_projection: depth_projection_matrix(), depth_lens_distortion: LensDistortion::default() }
    }

    fn box_layout(&self) -> Option<BoxLayout> {
        Some(synthetic_box_layout())
    }

    fn describe(&self) -> String {
        format!("synthetic scene {}", SCENE_NAMES[self.scene as usize])
    }

    fn start(&mut self, sink: Box<dyn FnMut(RawFrame) + Send>) {
        self.stop();
        let running = Arc::new(AtomicBool::new(true));
        self.running = Arc::clone(&running);
        let scene = self.scene;
        self.thread = Some(std::thread::spawn(move || stream_frames(scene, running, sink)));
    }

    fn stop(&mut self) {
        self.running.store(false, Ordering::Release);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for SyntheticSource {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boxlayout::BoxLayout;
    use crate::depth::file::DepthFile;
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{mpsc, Arc};
    use std::time::Duration;

    /// The G0 run's stream folder, from env `ARSANDBOX_TC_G0` (the run folder holding `streams/`); tests that
    /// need it skip without it.
    fn streams() -> String {
        format!("{}/streams", std::env::var("ARSANDBOX_TC_G0").unwrap_or_default())
    }

    /// Frames as tools/synth-kinect writes them (seconds = 20, 30 fps), not as SyntheticFrameSource.
    struct KinectFrames {
        base: Vec<i32>,
        seed: u32,
        f: i32,
        seconds: i32,
        morph: bool,
    }

    impl KinectFrames {
        fn new(name: &str, seconds: i32) -> Self {
            let scene = scene_from_name(name).unwrap();
            let mut base = vec![0i32; W * H];
            for y in 0..H as i32 {
                for x in 0..W as i32 {
                    let i = (y as usize) * W + (x as usize);
                    base[i] = if inside_synthetic_box(x, y) { raw_depth(scene_elevation(scene, x, y, 0.0, 0.0)) } else { INVALID_RAW_DEPTH };
                }
            }
            Self { base, seed: NOISE_SEED, f: 0, seconds, morph: scene == Scene::IslandMorph }
        }

        fn next(&mut self) -> Vec<u16> {
            let f = self.f;
            let ts = (f as f64) / 30.0;
            if self.morph && f % 4 == 0 {
                let mut praw = ts / (self.seconds as f64);
                if praw > 1.0 {
                    praw = 1.0;
                }
                let p = praw * praw * (3.0 - 2.0 * praw);
                for y in 0..H as i32 {
                    for x in 0..W as i32 {
                        let i = (y as usize) * W + (x as usize);
                        self.base[i] = if inside_synthetic_box(x, y) {
                            raw_depth(island_morph_elevation(x, y, p))
                        } else {
                            INVALID_RAW_DEPTH
                        };
                    }
                }
            }
            let frame = apply_sensor_noise(&self.base, &mut self.seed);
            self.f += 1;
            frame
        }
    }

    fn assert_frame_eq(frame_n: usize, got: &[u16], want: &[u16]) {
        assert_eq!(got.len(), want.len(), "frame {frame_n}: length {} vs {}", got.len(), want.len());
        if got == want {
            return;
        }
        let mut mismatches = 0usize;
        let mut first = None;
        for y in 0..H {
            for x in 0..W {
                let i = y * W + x;
                if got[i] != want[i] {
                    mismatches += 1;
                    if first.is_none() {
                        first = Some((x, y, got[i], want[i]));
                    }
                }
            }
        }
        let (x, y, g, w) = first.unwrap();
        panic!("frame {frame_n}: {mismatches} mismatches, first ({x}, {y}) got {g} want {w}");
    }

    fn check_oracle(scene_name: &str, frames: &[usize]) {
        let prefix = format!("{}/{scene_name}", streams());
        let depth_path = format!("{prefix}.depth");
        if !Path::new(&depth_path).exists() {
            eprintln!("skipping oracle {scene_name}: {depth_path} is missing");
            return;
        }
        let mut file = DepthFile::open(&prefix).unwrap_or_else(|e| panic!("{depth_path}: {e}"));
        let src = SyntheticSource::new(DEFAULT_SCENE).unwrap();
        assert_eq!(file.intrinsics.depth_projection, src.intrinsics().depth_projection);
        let wanted: std::collections::BTreeSet<usize> = frames.iter().copied().collect();
        let last = *frames.iter().max().unwrap();
        let mut kinect = KinectFrames::new(scene_name, 20);
        for n in 1..=last {
            let got = kinect.next();
            let frame = file.reader.next_frame().unwrap().unwrap_or_else(|| panic!("frame {n} missing from {depth_path}"));
            if wanted.contains(&n) {
                assert_frame_eq(n, &got, &frame.data);
            }
        }
    }

    #[test]
    fn oracle_maui() {
        check_oracle("maui", &[1, 2, 3, 150, 600]);
    }

    #[test]
    fn oracle_maui2() {
        check_oracle("maui2", &[1, 2, 3, 150, 600]);
    }

    #[test]
    fn oracle_islandmorph() {
        check_oracle("islandmorph", &[1, 5, 150, 300, 600]);
    }

    #[test]
    fn scene_from_name_matches_the_table() {
        let names = &SCENE_NAMES;
        assert_eq!(names.len(), 11);
        let mut seen = std::collections::BTreeSet::new();
        for n in names {
            assert!(seen.insert(*n), "duplicate {n}");
            assert!(scene_from_name(n).is_some(), "{n}");
        }
        assert_eq!(seen.len(), 11);
        assert_eq!(scene_from_name("natural"), Some(Scene::Maui));
        assert_eq!(scene_from_name("unknown"), None);
        assert_eq!(scene_from_name(""), None);
    }

    fn near(got: f64, want: f64) -> bool {
        (got - want).abs() < 0.00005
    }

    #[test]
    fn box_layout_matches_the_sandbox_corners() {
        let b = SyntheticSource::new("maui").unwrap().box_layout().unwrap();
        assert!(near(b.base_plane.normal[0], 0.0) && near(b.base_plane.normal[1], 0.0) && near(b.base_plane.normal[2], 1.0));
        assert!(near(b.base_plane.offset, -100.0), "offset {}", b.base_plane.offset);
        let expect = [[-50.8, -38.1, -100.0], [50.8, -38.1, -100.0], [-50.8, 38.1, -100.0], [50.8, 38.1, -100.0]];
        for (i, e) in expect.iter().enumerate() {
            for k in 0..3 {
                assert!(near(b.corners[i][k], e[k]), "corner {i} axis {k}: {} vs {}", b.corners[i][k], e[k]);
            }
        }
        let path = format!("{}/maui-boxlayout.txt", streams());
        let path = Path::new(&path);
        if !path.exists() {
            eprintln!("skipping box layout file compare: {} is missing", path.display());
            return;
        }
        let file = BoxLayout::read(path).unwrap();
        assert!(near(file.base_plane.offset, b.base_plane.offset));
        for k in 0..3 {
            assert!(near(file.base_plane.normal[k], b.base_plane.normal[k]));
        }
        for i in 0..4 {
            for k in 0..3 {
                assert!(near(file.corners[i][k], b.corners[i][k]), "file corner {i} axis {k}");
            }
        }
    }

    #[test]
    fn maui_frame_outside_the_box_is_invalid() {
        let frame = SceneGenerator::new(Scene::Maui).next_frame();
        assert_eq!(frame.len(), W * H);
        for y in 0..20 {
            for x in 0..W {
                assert_eq!(frame[y * W + x], 2047, "row {y} col {x}");
            }
        }
        for y in 404..424 {
            for x in 0..W {
                assert_eq!(frame[y * W + x], 2047, "row {y} col {x}");
            }
        }
        for y in 20..404 {
            for x in 0..W {
                let v = frame[y * W + x];
                assert!(v == 2047 || (1..=2046).contains(&v), "row {y} col {x} value {v}");
            }
        }
    }

    #[test]
    fn unknown_scene_and_describe() {
        match SyntheticSource::new("nope") {
            Err(msg) => assert_eq!(msg, "unknown synthetic scene \"nope\""),
            Ok(_) => panic!("expected an error for an unknown scene"),
        }
        assert_eq!(SyntheticSource::new(DEFAULT_SCENE).unwrap().describe(), "synthetic scene maui");
        assert_eq!(SyntheticSource::new("natural").unwrap().describe(), "synthetic scene maui");
    }

    #[test]
    fn streaming_delivers_three_frames_then_stops() {
        let (tx, rx) = mpsc::channel();
        let count = Arc::new(AtomicUsize::new(0));
        let count_t = Arc::clone(&count);
        let mut src = SyntheticSource::new("ramp").unwrap();
        src.start(Box::new(move |frame| {
            count_t.fetch_add(1, Ordering::SeqCst);
            let _ = tx.send(frame);
        }));
        let frames = [
            rx.recv_timeout(Duration::from_secs(5)).expect("frame 0"),
            rx.recv_timeout(Duration::from_secs(5)).expect("frame 1"),
            rx.recv_timeout(Duration::from_secs(5)).expect("frame 2"),
        ];
        let expect = [0.0, 1.0 / 30.0, 2.0 / 30.0];
        for (frame, time) in frames.iter().zip(expect) {
            assert_eq!(frame.width, W);
            assert_eq!(frame.height, H);
            assert!((frame.time - time).abs() < 1e-9, "time {} vs {time}", frame.time);
        }
        src.stop();
        let n = count.load(Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(count.load(Ordering::SeqCst), n, "a frame arrived after stop()");
    }
}
