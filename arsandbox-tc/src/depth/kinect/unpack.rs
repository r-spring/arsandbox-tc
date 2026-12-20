// AR Sandbox TC: unpacking Kinect v1 raw depth frames.
// Copyright (C) 2026 the AR Sandbox TC authors. Port of Kinect/Camera.cpp
// from Kreylos's Kinect package (kinect-5.1-fe8d8e0, GPL 2 or later).
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use std::fmt;

pub const DEPTH_W: usize = 640;
pub const DEPTH_H: usize = 480;
pub const RAW_FRAME_BYTES: usize = 422_400;

#[derive(Debug, PartialEq)]
pub struct UnpackError {
    pub expected: usize,
    pub got: usize,
}

impl fmt::Display for UnpackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.expected == self.got {
            f.write_str("The output length must be a multiple of eight.")
        } else {
            write!(f, "Expected {} packed bytes but got {}.", self.expected, self.got)
        }
    }
}

pub fn unpack_11bit(packed: &[u8], out: &mut [u16]) -> Result<(), UnpackError> {
    let tail = out.len() % 8;
    let expected = out.len() / 8 * 11 + (tail * 11).div_ceil(8);
    if tail != 0 || packed.len() != expected {
        return Err(UnpackError { expected, got: packed.len() });
    }

    for (bytes, values) in packed.chunks_exact(11).zip(out.chunks_exact_mut(8)) {
        let byte = |i: usize| u16::from(bytes[i]);
        values[0] = (byte(0) << 3) | (byte(1) >> 5);
        values[1] = ((byte(1) & 0x1f) << 6) | (byte(2) >> 2);
        values[2] = ((byte(2) & 0x03) << 9) | (byte(3) << 1) | (byte(4) >> 7);
        values[3] = ((byte(4) & 0x7f) << 4) | (byte(5) >> 4);
        values[4] = ((byte(5) & 0x0f) << 7) | (byte(6) >> 1);
        values[5] = ((byte(6) & 0x01) << 10) | (byte(7) << 2) | (byte(8) >> 6);
        values[6] = ((byte(8) & 0x3f) << 5) | (byte(9) >> 3);
        values[7] = ((byte(9) & 0x07) << 8) | byte(10);
    }
    Ok(())
}

pub fn decode_depth_frame(packed: &[u8]) -> Result<Vec<u16>, UnpackError> {
    if packed.len() != RAW_FRAME_BYTES {
        return Err(UnpackError { expected: RAW_FRAME_BYTES, got: packed.len() });
    }

    let mut out = vec![0; DEPTH_W * DEPTH_H];
    // Stream rows arrive bottom-first.
    for (bytes, row) in packed.chunks_exact(DEPTH_W * 11 / 8).zip(out.chunks_exact_mut(DEPTH_W).rev()) {
        unpack_11bit(bytes, row)?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::depth::INVALID_DEPTH;

    fn pack(values: &[u16]) -> Vec<u8> {
        let mut packed = vec![0; (values.len() * 11).div_ceil(8)];
        let mut bit_index = 0;
        for &value in values {
            for shift in (0..11).rev() {
                let bit = ((value >> shift) & 1) as u8;
                packed[bit_index / 8] |= bit << (7 - bit_index % 8);
                bit_index += 1;
            }
        }
        packed
    }

    #[test]
    fn unpack_one_then_zeros() {
        let mut out = [0; 8];
        unpack_11bit(&[0x00, 0x20, 0, 0, 0, 0, 0, 0, 0, 0, 0], &mut out).unwrap();
        assert_eq!(out, [1, 0, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn unpack_all_invalid() {
        let mut out = [0; 8];
        unpack_11bit(&[0xff; 11], &mut out).unwrap();
        assert_eq!(out, [INVALID_DEPTH; 8]);
    }

    #[test]
    fn unpack_round_trip() {
        let mut state = 1u32;
        let values: Vec<u16> = (0..DEPTH_W * DEPTH_H)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (state >> 21) as u16
            })
            .collect();
        let mut out = vec![0; values.len()];
        unpack_11bit(&pack(&values), &mut out).unwrap();
        assert_eq!(out, values);
    }

    #[test]
    fn unpack_wrong_length() {
        assert_eq!(unpack_11bit(&[0; 10], &mut [0; 8]), Err(UnpackError { expected: 11, got: 10 }));
        assert_eq!(unpack_11bit(&[0; 10], &mut [0; 7]), Err(UnpackError { expected: 10, got: 10 }));
    }

    #[test]
    fn decode_flips_rows() {
        let values: Vec<u16> = (0..DEPTH_W * DEPTH_H).map(|i| (i % 2048) as u16).collect();
        let out = decode_depth_frame(&pack(&values)).unwrap();
        for y in 0..DEPTH_H {
            for x in 0..DEPTH_W {
                assert_eq!(out[(DEPTH_H - 1 - y) * DEPTH_W + x], ((y * DEPTH_W + x) % 2048) as u16);
            }
        }
    }
}
