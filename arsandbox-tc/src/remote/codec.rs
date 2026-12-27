// AR Sandbox TC: adaptive lossless-on-u16 compression codec for 3D sandbox streaming.
// Copyright (C) 2026 the AR Sandbox TC authors. Spatial Paeth prediction and temporal delta coding adapted from
// IntraFrameCompressor.cpp and InterFrameCompressor.cpp of the AR Sandbox (Oliver Kreylos, GPL 2 or later).
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

//! Quantizes float height grids to `u16` (matching Kreylos's `Pixel.h` precision) and compresses them without
//! any hardcoded dataset-specific Huffman tables:
//!
//! - **Intra-frame (keyframe)**: serpentine (boustrophedon) Paeth predictor on `u16` samples, ZigZag-mapped so small
//!   signed residuals sit near zero, split into high/low byte planes (nearly all high bytes become `0x00`), then
//!   compressed with fast deflate (`flate2` / `miniz_oxide`).
//! - **Inter-frame (delta)**: changed-row bitmask skipping identical rows outright, per-changed-row `u16` temporal
//!   delta with ZigZag mapping and high/low byte-plane splitting, then compressed with fast deflate.
//! - **Raw fallback**: if compression would expand a frame, falls back to `CODEC_RAW`.

use super::{QuantRange, GRID_BATHY, GRID_SNOW, GRID_WATER, MAX_PAYLOAD_BYTES};
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::Compression;
use std::io::{self, Read, Write};

pub const CODEC_RAW: u8 = 0;
pub const CODEC_PAETH_DEFLATE: u8 = 1;
pub const CODEC_DELTA_DEFLATE: u8 = 2;

/// Keyframe header: `seq(8) + app_time_ms(8) + present_mask(1) + elev_min(4) + elev_max(4) + codec(1)`.
pub const KEYFRAME_HDR_LEN: usize = 26;
/// Delta frame header: `seq(8) + app_time_ms(8) + base_seq(8) + changed_mask(1) + codec(1)`.
pub const DELTA_HDR_LEN: usize = 26;

/// Quantizes a float grid into `u16` using linear scaling over `[range.min, range.max]`.
pub fn quantize_grid(src: &[f32], dst: &mut [u16], range: QuantRange) {
    debug_assert_eq!(src.len(), dst.len());
    let scale = 65535.0f32 / (range.max - range.min);
    let offset = 0.5f32 - range.min * scale;
    for (d, &s) in dst.iter_mut().zip(src.iter()) {
        let v = if s.is_finite() { s * scale + offset } else { 0.0 };
        *d = if v <= 0.0 {
            0
        } else if v >= 65535.0 {
            65535
        } else {
            v as u16
        };
    }
}

/// Unquantizes a `u16` grid back into floats over `[range.min, range.max]`.
pub fn unquantize_grid(src: &[u16], dst: &mut [f32], range: QuantRange) {
    debug_assert_eq!(src.len(), dst.len());
    let scale = (range.max - range.min) / 65535.0f32;
    let offset = range.min;
    for (d, &q) in dst.iter_mut().zip(src.iter()) {
        *d = q as f32 * scale + offset;
    }
}

/// Alan W. Paeth's PNG predictor across left/horizontal (`a`), above (`b`), and diagonal (`c`).
#[inline(always)]
fn predict_paeth(a: u16, b: u16, c: u16) -> u16 {
    let ai = a as i32;
    let bi = b as i32;
    let ci = c as i32;
    let p = ai + bi - ci;
    let da = (p - ai).abs();
    let db = (p - bi).abs();
    let dc = (p - ci).abs();
    if da <= db && da <= dc {
        a
    } else if db <= dc {
        b
    } else {
        c
    }
}

#[inline(always)]
fn zigzag_encode(delta: u16) -> u16 {
    let s = delta as i16;
    ((s << 1) ^ (s >> 15)) as u16
}

#[inline(always)]
fn zigzag_decode(zz: u16) -> u16 {
    (zz >> 1) ^ ((zz & 1).wrapping_neg())
}

/// Applies serpentine Paeth prediction and splits ZigZag residuals into `[hi_bytes..., lo_bytes...]`.
fn encode_paeth_planes(w: usize, h: usize, pixels: &[u16], out: &mut Vec<u8>) {
    let n = w * h;
    out.clear();
    out.resize(n * 2, 0);
    if w == 0 || h == 0 {
        return;
    }
    let (hi, lo) = out.split_at_mut(n);

    // Row 0 left-to-right; first pixel stored directly without ZigZag.
    let first = pixels[0];
    hi[0] = (first >> 8) as u8;
    lo[0] = first as u8;
    for x in 1..w {
        let zz = zigzag_encode(pixels[x].wrapping_sub(pixels[x - 1]));
        hi[x] = (zz >> 8) as u8;
        lo[x] = zz as u8;
    }

    // Remaining rows serpentine (odd rows R->L, even rows L->R), matching Kreylos's `IntraFrameCompressor`.
    for y in 1..h {
        let row = y * w;
        let prev = row - w;
        if y & 1 == 1 {
            let x0 = w - 1;
            let zz = zigzag_encode(pixels[row + x0].wrapping_sub(pixels[prev + x0]));
            hi[row + x0] = (zz >> 8) as u8;
            lo[row + x0] = zz as u8;
            for x in (0..x0).rev() {
                let pred = predict_paeth(pixels[row + x + 1], pixels[prev + x], pixels[prev + x + 1]);
                let zz = zigzag_encode(pixels[row + x].wrapping_sub(pred));
                hi[row + x] = (zz >> 8) as u8;
                lo[row + x] = zz as u8;
            }
        } else {
            let zz = zigzag_encode(pixels[row].wrapping_sub(pixels[prev]));
            hi[row] = (zz >> 8) as u8;
            lo[row] = zz as u8;
            for x in 1..w {
                let pred = predict_paeth(pixels[row + x - 1], pixels[prev + x], pixels[prev + x - 1]);
                let zz = zigzag_encode(pixels[row + x].wrapping_sub(pred));
                hi[row + x] = (zz >> 8) as u8;
                lo[row + x] = zz as u8;
            }
        }
    }
}

/// Inverse of `encode_paeth_planes`.
fn decode_paeth_planes(w: usize, h: usize, src: &[u8], out: &mut [u16]) -> io::Result<()> {
    let n = w * h;
    if src.len() != n * 2 || out.len() != n {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Paeth plane length mismatch."));
    }
    if w == 0 || h == 0 {
        return Ok(());
    }
    let (hi, lo) = src.split_at(n);
    let get = |i: usize| ((hi[i] as u16) << 8) | (lo[i] as u16);

    out[0] = get(0);
    for x in 1..w {
        out[x] = out[x - 1].wrapping_add(zigzag_decode(get(x)));
    }
    for y in 1..h {
        let row = y * w;
        let prev = row - w;
        if y & 1 == 1 {
            let x0 = w - 1;
            out[row + x0] = out[prev + x0].wrapping_add(zigzag_decode(get(row + x0)));
            for x in (0..x0).rev() {
                let pred = predict_paeth(out[row + x + 1], out[prev + x], out[prev + x + 1]);
                out[row + x] = pred.wrapping_add(zigzag_decode(get(row + x)));
            }
        } else {
            out[row] = out[prev].wrapping_add(zigzag_decode(get(row)));
            for x in 1..w {
                let pred = predict_paeth(out[row + x - 1], out[prev + x], out[prev + x - 1]);
                out[row + x] = pred.wrapping_add(zigzag_decode(get(row + x)));
            }
        }
    }
    Ok(())
}

/// Encodes changed rows as `[row_mask: ceil(h/8) bytes][hi_bytes of changed rows...][lo_bytes of changed rows...]`.
/// Returns `false` if `prev == cur` identically (so caller can clear that grid's bit in `changed_mask`).
fn encode_delta_rows(w: usize, h: usize, prev: &[u16], cur: &[u16], out: &mut Vec<u8>) -> bool {
    let mask_len = h.div_ceil(8);
    out.clear();
    out.resize(mask_len, 0);
    let mut changed_rows = Vec::new();
    for y in 0..h {
        let off = y * w;
        if prev[off..off + w] != cur[off..off + w] {
            out[y >> 3] |= 1 << (y & 7);
            changed_rows.push(y);
        }
    }
    if changed_rows.is_empty() {
        out.clear();
        return false;
    }
    let plane_len = changed_rows.len() * w;
    out.resize(mask_len + plane_len * 2, 0);
    let (mask_and_hi, lo) = out.split_at_mut(mask_len + plane_len);
    let hi = &mut mask_and_hi[mask_len..];
    for (ri, &y) in changed_rows.iter().enumerate() {
        let src_off = y * w;
        let dst_off = ri * w;
        // Spatial-temporal predictor: horizontal diff of the temporal delta crushes moving waves AND flat water rises.
        let mut prev_d = 0u16;
        for x in 0..w {
            let d = cur[src_off + x].wrapping_sub(prev[src_off + x]);
            let zz = zigzag_encode(d.wrapping_sub(prev_d));
            prev_d = d;
            hi[dst_off + x] = (zz >> 8) as u8;
            lo[dst_off + x] = zz as u8;
        }
    }
    true
}

/// Applies changed-row delta planes from `src` onto `dst` (which starts holding `prev`).
fn decode_delta_rows(w: usize, h: usize, src: &[u8], dst: &mut [u16]) -> io::Result<()> {
    let mask_len = h.div_ceil(8);
    if src.len() < mask_len || dst.len() != w * h {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Delta row payload too short."));
    }
    let mask = &src[..mask_len];
    let mut changed_rows = Vec::new();
    for y in 0..h {
        if (mask[y >> 3] & (1 << (y & 7))) != 0 {
            changed_rows.push(y);
        }
    }
    let plane_len = changed_rows.len() * w;
    let body = &src[mask_len..];
    if body.len() != plane_len * 2 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Delta row plane length mismatch."));
    }
    let (hi, lo) = body.split_at(plane_len);
    for (ri, &y) in changed_rows.iter().enumerate() {
        let dst_off = y * w;
        let src_off = ri * w;
        let mut prev_d = 0u16;
        for x in 0..w {
            let zz = ((hi[src_off + x] as u16) << 8) | (lo[src_off + x] as u16);
            let d = prev_d.wrapping_add(zigzag_decode(zz));
            prev_d = d;
            dst[dst_off + x] = dst[dst_off + x].wrapping_add(d);
        }
    }
    Ok(())
}

fn deflate_fast(input: &[u8]) -> io::Result<Vec<u8>> {
    let mut enc = DeflateEncoder::new(Vec::with_capacity((input.len() / 4).max(64)), Compression::fast());
    enc.write_all(input)?;
    enc.finish()
}

fn inflate_bounded(input: &[u8], expected_max: usize) -> io::Result<Vec<u8>> {
    let mut dec = DeflateDecoder::new(input);
    let mut out = Vec::with_capacity(expected_max.min(256 * 1024));
    let mut limited = (&mut dec).take((expected_max as u64).saturating_add(1));
    limited.read_to_end(&mut out)?;
    if out.len() > expected_max {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Decompressed grid payload exceeds expected size."));
    }
    Ok(out)
}

fn append_u16_raw(grid: &[u16], out: &mut Vec<u8>) {
    out.reserve(grid.len() * 2);
    for &v in grid {
        out.extend_from_slice(&v.to_le_bytes());
    }
}

fn read_u16_raw(src: &[u8], dst: &mut [u16]) -> io::Result<()> {
    if src.len() != dst.len() * 2 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Raw grid payload length mismatch."));
    }
    for (d, c) in dst.iter_mut().zip(src.chunks_exact(2)) {
        *d = u16::from_le_bytes([c[0], c[1]]);
    }
    Ok(())
}

/// Reusable encoder scratch buffers so encoding allocates minimally on steady-state frames.
#[derive(Default)]
pub struct EncoderScratch {
    planes: Vec<u8>,
}

/// Holds the quantized bathymetry and water surface grids.
#[derive(Clone)]
pub struct QuantizedFrame {
    pub grid_size: (usize, usize),
    pub bathy_size: (usize, usize),
    pub quant: QuantRange,
    pub bathymetry: Vec<u16>,
    pub water_level: Vec<u16>,
    pub has_water: bool,
}

impl QuantizedFrame {
    pub fn new(grid_size: (usize, usize), quant: QuantRange) -> Self {
        let bathy_size = (grid_size.0 - 1, grid_size.1 - 1);
        QuantizedFrame {
            grid_size,
            bathy_size,
            quant,
            bathymetry: vec![0; bathy_size.0 * bathy_size.1],
            water_level: vec![0; grid_size.0 * grid_size.1],
            has_water: false,
        }
    }

    pub fn raw_bytes_present(&self) -> usize {
        self.bathymetry.len() * 2 + if self.has_water { self.water_level.len() * 2 } else { 0 }
    }
}

/// Encodes a full keyframe packet payload (`KEYFRAME_HDR_LEN` header + compressed or raw body).
pub fn encode_keyframe(seq: u64, app_time_ms: u64, frame: &QuantizedFrame, scratch: &mut EncoderScratch) -> io::Result<Vec<u8>> {
    let present_mask = GRID_BATHY | if frame.has_water { GRID_WATER } else { 0 };

    // Build concatenated Paeth byte-planes across present grids and compress once for better ratio.
    let mut combined = Vec::with_capacity(frame.raw_bytes_present());
    let (bw, bh) = frame.bathy_size;
    let (gw, gh) = frame.grid_size;
    encode_paeth_planes(bw, bh, &frame.bathymetry, &mut scratch.planes);
    combined.extend_from_slice(&scratch.planes);
    if frame.has_water {
        encode_paeth_planes(gw, gh, &frame.water_level, &mut scratch.planes);
        combined.extend_from_slice(&scratch.planes);
    }

    let compressed = deflate_fast(&combined)?;
    let use_raw = compressed.len() >= combined.len();
    let codec = if use_raw { CODEC_RAW } else { CODEC_PAETH_DEFLATE };

    let mut out = Vec::with_capacity(KEYFRAME_HDR_LEN + if use_raw { combined.len() } else { compressed.len() });
    out.extend_from_slice(&seq.to_le_bytes());
    out.extend_from_slice(&app_time_ms.to_le_bytes());
    out.push(present_mask);
    out.extend_from_slice(&frame.quant.min.to_le_bytes());
    out.extend_from_slice(&frame.quant.max.to_le_bytes());
    out.push(codec);
    if use_raw {
        append_u16_raw(&frame.bathymetry, &mut out);
        if frame.has_water {
            append_u16_raw(&frame.water_level, &mut out);
        }
    } else {
        out.extend_from_slice(&compressed);
    }
    if out.len() > MAX_PAYLOAD_BYTES {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Encoded keyframe exceeds MAX_PAYLOAD_BYTES."));
    }
    Ok(out)
}

/// Decoded keyframe metadata.
pub struct DecodedKeyframeInfo {
    pub seq: u64,
    pub app_time_ms: u64,
    pub quant: QuantRange,
    pub present_mask: u8,
}

/// Decodes a keyframe payload into `target`.
pub fn decode_keyframe(bytes: &[u8], target: &mut QuantizedFrame) -> io::Result<DecodedKeyframeInfo> {
    if bytes.len() < KEYFRAME_HDR_LEN {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Truncated keyframe header."));
    }
    let seq = u64::from_le_bytes(bytes[0..8].try_into().unwrap());
    let app_time_ms = u64::from_le_bytes(bytes[8..16].try_into().unwrap());
    let present_mask = bytes[16];
    let elev_min = f32::from_le_bytes(bytes[17..21].try_into().unwrap());
    let elev_max = f32::from_le_bytes(bytes[21..25].try_into().unwrap());
    let codec = bytes[25];
    if !elev_min.is_finite() || !elev_max.is_finite() || elev_max <= elev_min {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Invalid keyframe elevation range."));
    }
    let body = &bytes[KEYFRAME_HDR_LEN..];
    let (bw, bh) = target.bathy_size;
    let (gw, gh) = target.grid_size;
    let b_bytes = if present_mask & GRID_BATHY != 0 { bw * bh * 2 } else { 0 };
    let w_bytes = if present_mask & GRID_WATER != 0 { gw * gh * 2 } else { 0 };
    // The retired plane is last in a v1 keyframe. Count its bytes without storing its values.
    let legacy_bytes = if present_mask & GRID_SNOW != 0 { gw * gh * 2 } else { 0 };
    let expected = b_bytes + w_bytes + legacy_bytes;

    match codec {
        CODEC_RAW => {
            if body.len() != expected {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "Raw keyframe size mismatch."));
            }
            let mut off = 0;
            if present_mask & GRID_BATHY != 0 {
                read_u16_raw(&body[off..off + b_bytes], &mut target.bathymetry)?;
                off += b_bytes;
            }
            if present_mask & GRID_WATER != 0 {
                read_u16_raw(&body[off..off + w_bytes], &mut target.water_level)?;
            } else {
                target.water_level.fill(0);
            }
        }
        CODEC_PAETH_DEFLATE => {
            let planes = inflate_bounded(body, expected)?;
            if planes.len() != expected {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "Decompressed keyframe size mismatch."));
            }
            let mut off = 0;
            if present_mask & GRID_BATHY != 0 {
                decode_paeth_planes(bw, bh, &planes[off..off + b_bytes], &mut target.bathymetry)?;
                off += b_bytes;
            }
            if present_mask & GRID_WATER != 0 {
                decode_paeth_planes(gw, gh, &planes[off..off + w_bytes], &mut target.water_level)?;
            } else {
                target.water_level.fill(0);
            }
        }
        other => {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("Unsupported keyframe codec {other}.")));
        }
    }
    target.quant = QuantRange { min: elev_min, max: elev_max };
    target.has_water = present_mask & GRID_WATER != 0;
    Ok(DecodedKeyframeInfo { seq, app_time_ms, quant: target.quant, present_mask })
}

/// Encodes a delta frame payload relative to `prev`. Returns `Ok(None)` if nothing changed at all.
pub fn encode_delta(
    seq: u64,
    app_time_ms: u64,
    base_seq: u64,
    prev: &QuantizedFrame,
    cur: &QuantizedFrame,
    scratch: &mut EncoderScratch,
) -> io::Result<Option<Vec<u8>>> {
    let (bw, bh) = cur.bathy_size;
    let (gw, gh) = cur.grid_size;
    let mut changed_mask = 0u8;
    let mut combined = Vec::new();

    if encode_delta_rows(bw, bh, &prev.bathymetry, &cur.bathymetry, &mut scratch.planes) {
        changed_mask |= GRID_BATHY;
        let len = scratch.planes.len() as u32;
        combined.extend_from_slice(&len.to_le_bytes());
        combined.extend_from_slice(&scratch.planes);
    }
    if cur.has_water && encode_delta_rows(gw, gh, &prev.water_level, &cur.water_level, &mut scratch.planes) {
        changed_mask |= GRID_WATER;
        let len = scratch.planes.len() as u32;
        combined.extend_from_slice(&len.to_le_bytes());
        combined.extend_from_slice(&scratch.planes);
    }
    if changed_mask == 0 {
        return Ok(None);
    }

    let compressed = deflate_fast(&combined)?;
    let raw_bytes = (if changed_mask & GRID_BATHY != 0 { cur.bathymetry.len() * 2 } else { 0 })
        + (if changed_mask & GRID_WATER != 0 { cur.water_level.len() * 2 } else { 0 });
    let use_raw = compressed.len() >= raw_bytes;
    let codec = if use_raw { CODEC_RAW } else { CODEC_DELTA_DEFLATE };

    let mut out = Vec::with_capacity(DELTA_HDR_LEN + if use_raw { raw_bytes } else { compressed.len() });
    out.extend_from_slice(&seq.to_le_bytes());
    out.extend_from_slice(&app_time_ms.to_le_bytes());
    out.extend_from_slice(&base_seq.to_le_bytes());
    out.push(changed_mask);
    out.push(codec);
    if use_raw {
        if changed_mask & GRID_BATHY != 0 {
            append_u16_raw(&cur.bathymetry, &mut out);
        }
        if changed_mask & GRID_WATER != 0 {
            append_u16_raw(&cur.water_level, &mut out);
        }
    } else {
        out.extend_from_slice(&compressed);
    }
    if out.len() > MAX_PAYLOAD_BYTES {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Encoded delta frame exceeds MAX_PAYLOAD_BYTES."));
    }
    Ok(Some(out))
}

/// Decoded delta header metadata.
pub struct DecodedDeltaInfo {
    pub seq: u64,
    pub app_time_ms: u64,
    pub base_seq: u64,
    pub changed_mask: u8,
}

/// Parses only the delta frame header so the client can validate `base_seq` before mutating state.
pub fn peek_delta_header(bytes: &[u8]) -> io::Result<DecodedDeltaInfo> {
    if bytes.len() < DELTA_HDR_LEN {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Truncated delta header."));
    }
    Ok(DecodedDeltaInfo {
        seq: u64::from_le_bytes(bytes[0..8].try_into().unwrap()),
        app_time_ms: u64::from_le_bytes(bytes[8..16].try_into().unwrap()),
        base_seq: u64::from_le_bytes(bytes[16..24].try_into().unwrap()),
        changed_mask: bytes[24],
    })
}

/// Decodes a delta frame payload in place on top of `target` (which must hold `base_seq`).
pub fn decode_delta(bytes: &[u8], target: &mut QuantizedFrame) -> io::Result<DecodedDeltaInfo> {
    let info = peek_delta_header(bytes)?;
    let codec = bytes[25];
    let body = &bytes[DELTA_HDR_LEN..];
    let (bw, bh) = target.bathy_size;
    let (gw, gh) = target.grid_size;
    let mask = info.changed_mask;

    match codec {
        CODEC_RAW => {
            let mut off = 0;
            if mask & GRID_BATHY != 0 {
                let len = bw * bh * 2;
                let slice = body.get(off..off + len).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Raw delta bathy truncated."))?;
                read_u16_raw(slice, &mut target.bathymetry)?;
                off += len;
            }
            if mask & GRID_WATER != 0 {
                let len = gw * gh * 2;
                let slice = body.get(off..off + len).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Raw delta water truncated."))?;
                read_u16_raw(slice, &mut target.water_level)?;
                off += len;
                target.has_water = true;
            }
            if mask & GRID_SNOW != 0 {
                off += gw * gh * 2;
            }
            if off != body.len() {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "Trailing bytes in raw delta frame."));
            }
        }
        CODEC_DELTA_DEFLATE => {
            let max_expected = (if mask & GRID_BATHY != 0 { 4 + bh.div_ceil(8) + bw * bh * 2 } else { 0 })
                + (if mask & GRID_WATER != 0 { 4 + gh.div_ceil(8) + gw * gh * 2 } else { 0 })
                + (if mask & GRID_SNOW != 0 { 4 + gh.div_ceil(8) + gw * gh * 2 } else { 0 });
            let planes = inflate_bounded(body, max_expected)?;
            let mut off = 0;
            fn take_chunk<'a>(data: &'a [u8], off: &mut usize) -> io::Result<&'a [u8]> {
                let hdr = data.get(*off..*off + 4).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Delta chunk header truncated."))?;
                let len = u32::from_le_bytes(hdr.try_into().unwrap()) as usize;
                *off += 4;
                let chunk = data.get(*off..*off + len).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Delta chunk body truncated."))?;
                *off += len;
                Ok(chunk)
            }
            if mask & GRID_BATHY != 0 {
                let chunk = take_chunk(&planes, &mut off)?;
                decode_delta_rows(bw, bh, chunk, &mut target.bathymetry)?;
            }
            if mask & GRID_WATER != 0 {
                let chunk = take_chunk(&planes, &mut off)?;
                decode_delta_rows(gw, gh, chunk, &mut target.water_level)?;
                target.has_water = true;
            }
            if mask & GRID_SNOW != 0 {
                take_chunk(&planes, &mut off)?;
            }
            if off != planes.len() {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "Trailing bytes in delta planes."));
            }
        }
        other => {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("Unsupported delta codec {other}.")));
        }
    }
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_snow_packets_keep_terrain_and_water_decodable() {
        let quant = QuantRange { min: -3.0, max: 6.0 };
        let bathy = [300u16];
        let water = [400u16, 500, 600, 700];
        let new_water = [405u16, 505, 605, 705];
        let legacy_snow = [10u16, 20, 30, 40];

        for compressed in [false, true] {
            let mut key = Vec::new();
            key.extend_from_slice(&1u64.to_le_bytes());
            key.extend_from_slice(&0u64.to_le_bytes());
            key.push(GRID_BATHY | GRID_WATER | GRID_SNOW);
            key.extend_from_slice(&quant.min.to_le_bytes());
            key.extend_from_slice(&quant.max.to_le_bytes());
            key.push(if compressed { CODEC_PAETH_DEFLATE } else { CODEC_RAW });

            let mut delta = Vec::new();
            delta.extend_from_slice(&2u64.to_le_bytes());
            delta.extend_from_slice(&33u64.to_le_bytes());
            delta.extend_from_slice(&1u64.to_le_bytes());
            delta.push(GRID_WATER | GRID_SNOW);
            delta.push(if compressed { CODEC_DELTA_DEFLATE } else { CODEC_RAW });

            if compressed {
                let mut plane = Vec::new();
                let mut body = Vec::new();
                for (width, height, values) in [(1, 1, &bathy[..]), (2, 2, &water[..]), (2, 2, &legacy_snow[..])] {
                    encode_paeth_planes(width, height, values, &mut plane);
                    body.extend_from_slice(&plane);
                }
                key.extend_from_slice(&deflate_fast(&body).unwrap());

                body.clear();
                for (previous, next) in [(&water, &new_water), (&legacy_snow, &[11, 21, 31, 41])] {
                    assert!(encode_delta_rows(2, 2, previous, next, &mut plane));
                    body.extend_from_slice(&(plane.len() as u32).to_le_bytes());
                    body.extend_from_slice(&plane);
                }
                delta.extend_from_slice(&deflate_fast(&body).unwrap());
            } else {
                append_u16_raw(&bathy, &mut key);
                append_u16_raw(&water, &mut key);
                append_u16_raw(&legacy_snow, &mut key);
                append_u16_raw(&new_water, &mut delta);
                append_u16_raw(&[11, 21, 31, 41], &mut delta);
            }

            let mut target = QuantizedFrame::new((2, 2), quant);
            assert_eq!(decode_keyframe(&key, &mut target).unwrap().seq, 1);
            assert!(target.has_water);
            assert_eq!(target.bathymetry, bathy);
            assert_eq!(target.water_level, water);
            assert_eq!(decode_delta(&delta, &mut target).unwrap().base_seq, 1);
            assert_eq!(target.bathymetry, bathy);
            assert_eq!(target.water_level, new_water);
        }
    }
}
