// AR Sandbox TC: Kinect v1 factory depth calibration and projection.
// Copyright (C) 2026 the AR Sandbox TC authors. Port of Kinect/Camera.cpp and KinectUtil.cpp
// from Kreylos's Kinect package (kinect-5.1-fe8d8e0, GPL 2 or later).
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use super::unpack::{DEPTH_H, DEPTH_W};
use crate::geom::Mat4;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Calibration {
    pub constant_shift: u16,
    pub dcmos_emitter_dist: f32,
    pub reference_distance: f32,
    pub reference_pixel_size: f32,
}

pub fn parse_calibration(subset2: &[u8], subset3: &[u8]) -> Result<Calibration, String> {
    if subset2.len() < 12 {
        return Err("Calibration subset 2 is too short for the constant shift.".into());
    }
    if subset3.len() < 118 {
        return Err("Calibration subset 3 is too short for the depth parameters.".into());
    }
    Ok(Calibration {
        constant_shift: u16::from_le_bytes(subset2[10..12].try_into().unwrap()),
        dcmos_emitter_dist: f32::from_le_bytes(subset3[102..106].try_into().unwrap()),
        reference_distance: f32::from_le_bytes(subset3[110..114].try_into().unwrap()),
        reference_pixel_size: f32::from_le_bytes(subset3[114..118].try_into().unwrap()),
    })
}

pub fn depth_projection(c: &Calibration) -> Mat4 {
    let e = f64::from(c.dcmos_emitter_dist);
    let r = f64::from(c.reference_distance);
    let p = f64::from(c.reference_pixel_size);
    let c = f64::from(c.constant_shift);
    let numerator = 10.0 * (4.0 * e * r) / p;
    let denominator = 4.0 * e / p + 4.0 * c + 1.5;
    let scale = 2.0 * p / r;
    let mut depth = [
        [scale, 0.0, 0.0, -scale * DEPTH_W as f64 / 2.0],
        [0.0, scale, 0.0, -scale * DEPTH_H as f64 / 2.0],
        [0.0, 0.0, 0.0, -1.0],
        [0.0, 0.0, -1.0 / numerator, denominator / numerator],
    ];
    // Convert the camera-space coordinates from millimetres to centimetres.
    for value in depth[..3].iter_mut().flatten() {
        *value *= 0.1;
    }
    depth
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::transform;

    const EXAMPLE: Calibration = Calibration {
        constant_shift: 210,
        dcmos_emitter_dist: 7.5,
        reference_distance: 120.0,
        reference_pixel_size: 0.1042,
    };

    #[test]
    fn parse_reads_the_depth_fields() {
        let mut subset2 = [0; 12];
        subset2[10..12].copy_from_slice(&EXAMPLE.constant_shift.to_le_bytes());
        let mut subset3 = [0; 342];
        subset3[102..106].copy_from_slice(&EXAMPLE.dcmos_emitter_dist.to_le_bytes());
        subset3[106..110].copy_from_slice(&9.0_f32.to_le_bytes());
        subset3[110..114].copy_from_slice(&EXAMPLE.reference_distance.to_le_bytes());
        subset3[114..118].copy_from_slice(&EXAMPLE.reference_pixel_size.to_le_bytes());
        assert_eq!(parse_calibration(&subset2, &subset3[..330]), Ok(EXAMPLE));
        assert_eq!(parse_calibration(&subset2, &subset3), Ok(EXAMPLE));
    }

    #[test]
    fn parse_rejects_short_reply() {
        assert!(parse_calibration(&[0; 12], &[0; 110]).is_err());
        assert!(parse_calibration(&[0; 11], &[0; 330]).is_err());
    }

    #[test]
    fn depth_projection_worked_example() {
        // Python struct rounded e=7.5, r=120.0 and p=0.1042 to f32 before evaluating the formula with c=210.
        let expected: Mat4 = [
            [0.000_173_666_663_467_884_1, 0.0, 0.0, -0.055_573_332_309_722_9],
            [0.0, 0.000_173_666_663_467_884_1, 0.0, -0.041_679_999_232_292_18],
            [0.0, 0.0, 0.0, -0.1],
            [0.0, 0.0, -2.894_444_391_131_401e-6, 0.003_269_008_288_470_407],
        ];
        let actual = depth_projection(&EXAMPLE);
        for (actual, expected) in actual.into_iter().flatten().zip(expected.into_iter().flatten()) {
            assert!((actual - expected).abs() <= expected.abs() * 1e-12, "Expected {expected}, got {actual}");
        }
    }

    #[test]
    fn depth_projection_centre_is_on_axis() {
        let [x, y, _, _] = transform(&depth_projection(&EXAMPLE), [320.0, 240.0, 500.0, 1.0]);
        assert!(x.abs() <= 1e-12);
        assert!(y.abs() <= 1e-12);
    }
}
