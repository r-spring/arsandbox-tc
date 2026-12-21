// AR Sandbox TC: unpacking Kinect v1 raw depth frames.
// Copyright (C) 2026 the AR Sandbox TC authors. Port of Kinect/Camera.cpp
// from Kreylos's Kinect package (kinect-5.1-fe8d8e0, GPL 2 or later).
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

pub const DEPTH_W: usize = 640;
pub const DEPTH_H: usize = 480;
pub const RAW_FRAME_BYTES: usize = 422_400;

/// Eight 11-bit values from each 11 bytes, as many groups as both hold.
pub fn unpack_11bit(packed: &[u8], out: &mut [u16]) {
    for (bytes, values) in packed.chunks_exact(11).zip(out.chunks_exact_mut(8)) {
        let b: &[u8; 11] = bytes.try_into().unwrap();
        let v: &mut [u16; 8] = values.try_into().unwrap();
        let mut buf = [0u8; 16];
        buf[5..16].copy_from_slice(b);
        let w = u128::from_be_bytes(buf);
        v[0] = ((w >> 77) & 0x7ff) as u16;
        v[1] = ((w >> 66) & 0x7ff) as u16;
        v[2] = ((w >> 55) & 0x7ff) as u16;
        v[3] = ((w >> 44) & 0x7ff) as u16;
        v[4] = ((w >> 33) & 0x7ff) as u16;
        v[5] = ((w >> 22) & 0x7ff) as u16;
        v[6] = ((w >> 11) & 0x7ff) as u16;
        v[7] = (w & 0x7ff) as u16;
    }
}

/// Decodes a whole frame into `out`, reusing its allocation; returns `false` for wrong input length.
pub fn decode_depth_frame_into(packed: &[u8], out: &mut Vec<u16>) -> bool {
    if packed.len() != RAW_FRAME_BYTES {
        return false;
    }
    let n = DEPTH_W * DEPTH_H;
    if out.len() != n {
        out.resize(n, 0);
    }
    // Stream rows arrive bottom-first.
    for (bytes, row) in packed.chunks_exact(DEPTH_W * 11 / 8).zip(out.chunks_exact_mut(DEPTH_W).rev()) {
        unpack_11bit(bytes, row);
    }
    true
}

/// A whole frame; `None` for anything else (the assembler hands over whole frames only).
pub fn decode_depth_frame(packed: &[u8]) -> Option<Vec<u16>> {
    let mut out = Vec::new();
    decode_depth_frame_into(packed, &mut out).then_some(out)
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
        unpack_11bit(&[0x00, 0x20, 0, 0, 0, 0, 0, 0, 0, 0, 0], &mut out);
        assert_eq!(out, [1, 0, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn unpack_all_invalid() {
        let mut out = [0; 8];
        unpack_11bit(&[0xff; 11], &mut out);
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
        unpack_11bit(&pack(&values), &mut out);
        assert_eq!(out, values);
    }

    #[test]
    fn decode_flips_rows() {
        let values: Vec<u16> = (0..DEPTH_W * DEPTH_H).map(|i| (i % 2048) as u16).collect();
        let out = decode_depth_frame(&pack(&values)).unwrap();
        assert!(decode_depth_frame(&[0; 11]).is_none());
        for y in 0..DEPTH_H {
            for x in 0..DEPTH_W {
                assert_eq!(out[(DEPTH_H - 1 - y) * DEPTH_W + x], ((y * DEPTH_W + x) % 2048) as u16);
            }
        }
    }
}
