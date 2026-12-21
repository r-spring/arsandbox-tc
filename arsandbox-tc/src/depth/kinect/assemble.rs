// AR Sandbox TC: assemble Kinect v1 depth packets into raw frames.
// Copyright (C) 2026 the AR Sandbox TC authors. Port of Kinect/Camera.cpp
// from Kreylos's Kinect package (kinect-5.1-fe8d8e0, GPL 2 or later).
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

pub const DEPTH_FLAG_BASE: u8 = 0x70;
pub const DEPTH_PACKET_BYTES: usize = 1760;

const HEADER_BYTES: usize = 12;

pub enum Push {
    Nothing,
    Frame(Vec<u8>),
    Dropped,
}

pub struct FrameAssembler {
    flag_base: u8,
    raw_frame_bytes: usize,
    buf: Vec<u8>,
    spare: Option<Vec<u8>>,
    active: bool,
    broken: bool,
}

impl FrameAssembler {
    pub fn new(flag_base: u8, raw_frame_bytes: usize) -> Self {
        Self { flag_base, raw_frame_bytes, buf: Vec::new(), spare: None, active: false, broken: false }
    }

    /// Returns a frame buffer handed out by `Push::Frame` so the next frame does not allocate.
    pub fn recycle(&mut self, mut buf: Vec<u8>) {
        if self.spare.is_none() && buf.capacity() >= self.raw_frame_bytes {
            buf.clear();
            self.spare = Some(buf);
        }
    }

    pub fn push(&mut self, packet: &[u8]) -> Push {
        if packet.len() < HEADER_BYTES || !packet.starts_with(b"RB") {
            return Push::Nothing;
        }
        let kind = i16::from(packet[3]) - i16::from(self.flag_base);
        match kind {
            1 => {
                if self.buf.capacity() < self.raw_frame_bytes {
                    self.buf = self.spare.take().unwrap_or_else(|| Vec::with_capacity(self.raw_frame_bytes));
                }
                self.buf.clear();
                self.active = true;
                self.broken = false;
            }
            2 | 5 if self.active => {}
            _ => return Push::Nothing,
        }

        if !self.broken {
            let payload = &packet[HEADER_BYTES..];
            if payload.len() <= self.raw_frame_bytes - self.buf.len() {
                self.buf.extend_from_slice(payload);
            } else {
                self.broken = true;
            }
        }
        if kind != 5 {
            return Push::Nothing;
        }

        self.active = false;
        let broken = self.broken;
        self.broken = false;
        // Kreylos submits short frames with the intact check disabled. Drop them here so diagnostics can count them.
        if !broken && self.buf.len() == self.raw_frame_bytes {
            let next = self.spare.take().unwrap_or_default();
            Push::Frame(std::mem::replace(&mut self.buf, next))
        } else {
            self.buf.clear();
            Push::Dropped
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::unpack::RAW_FRAME_BYTES;
    use super::*;

    fn packet(flag_base: u8, kind: u8, payload: &[u8]) -> Vec<u8> {
        let mut packet = vec![0; HEADER_BYTES];
        packet[..4].copy_from_slice(&[0x52, 0x42, 0, flag_base + kind]);
        packet.extend_from_slice(payload);
        packet
    }

    fn raw_frame() -> Vec<u8> {
        let mut state = 1u32;
        (0..RAW_FRAME_BYTES)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (state >> 24) as u8
            })
            .collect()
    }

    fn frame_packets(frame: &[u8]) -> (Vec<Vec<u8>>, Vec<u8>) {
        let mut chunks = frame.chunks_exact(DEPTH_PACKET_BYTES - HEADER_BYTES);
        assert_eq!(chunks.remainder().len(), 1132);
        let mut packets = vec![packet(DEPTH_FLAG_BASE, 1, chunks.next().unwrap())];
        packets.extend(chunks.by_ref().map(|payload| packet(DEPTH_FLAG_BASE, 2, payload)));
        (packets, packet(DEPTH_FLAG_BASE, 5, chunks.remainder()))
    }

    #[test]
    fn assemble_whole_frame() {
        let frame = raw_frame();
        let (packets, end) = frame_packets(&frame);
        let mut assembler = FrameAssembler::new(DEPTH_FLAG_BASE, RAW_FRAME_BYTES);
        for packet in &packets {
            assert!(matches!(assembler.push(packet), Push::Nothing));
        }
        assert!(matches!(assembler.push(&end), Push::Frame(bytes) if bytes == frame));
    }

    #[test]
    fn assemble_short_frame() {
        let frame = raw_frame();
        let (mut packets, end) = frame_packets(&frame);
        packets.remove(1);
        let mut assembler = FrameAssembler::new(DEPTH_FLAG_BASE, RAW_FRAME_BYTES);
        for packet in &packets {
            assert!(matches!(assembler.push(packet), Push::Nothing));
        }
        assert!(matches!(assembler.push(&end), Push::Dropped));
    }

    #[test]
    fn assemble_ignores_noise() {
        let frame = raw_frame();
        let (packets, end) = frame_packets(&frame);
        let mut assembler = FrameAssembler::new(DEPTH_FLAG_BASE, RAW_FRAME_BYTES);
        let start = packet(DEPTH_FLAG_BASE, 1, &[]);
        let mut wrong_magic = start.clone();
        wrong_magic[0] = 0;
        for packet in [
            &start[..11],
            &wrong_magic,
            &packet(DEPTH_FLAG_BASE, 2, &[1]),
            &packet(DEPTH_FLAG_BASE, 3, &[1]),
        ] {
            assert!(matches!(assembler.push(packet), Push::Nothing));
        }
        for packet in &packets {
            assert!(matches!(assembler.push(packet), Push::Nothing));
        }
        assert!(matches!(assembler.push(&end), Push::Frame(bytes) if bytes == frame));
    }

    #[test]
    fn assemble_restart() {
        let mut assembler = FrameAssembler::new(DEPTH_FLAG_BASE, 6);
        for (kind, payload) in [(1, [9, 8]), (2, [7, 6]), (1, [1, 2]), (2, [3, 4])] {
            assert!(matches!(assembler.push(&packet(DEPTH_FLAG_BASE, kind, &payload)), Push::Nothing));
        }
        let end = packet(DEPTH_FLAG_BASE, 5, &[5, 6]);
        assert!(matches!(assembler.push(&end), Push::Frame(bytes) if bytes == [1, 2, 3, 4, 5, 6]));
    }

    #[test]
    fn assemble_drops_overflowed_frame_even_if_later_packets_fit() {
        let mut assembler = FrameAssembler::new(DEPTH_FLAG_BASE, 4);
        let start = packet(DEPTH_FLAG_BASE, 1, &[1, 2]);
        let middle = packet(DEPTH_FLAG_BASE, 2, &[9, 9, 9]);
        let end = packet(DEPTH_FLAG_BASE, 5, &[3, 4]);
        assert!(matches!(assembler.push(&start), Push::Nothing));
        assert!(matches!(assembler.push(&middle), Push::Nothing));
        assert!(matches!(assembler.push(&end), Push::Dropped));
        assert!(matches!(assembler.push(&end), Push::Nothing));
    }

    #[test]
    fn assemble_recycles_buffer() {
        let frame = raw_frame();
        let (packets, end) = frame_packets(&frame);
        let mut assembler = FrameAssembler::new(DEPTH_FLAG_BASE, RAW_FRAME_BYTES);
        for packet in &packets {
            assert!(matches!(assembler.push(packet), Push::Nothing));
        }
        let Push::Frame(buf) = assembler.push(&end) else { panic!("expected frame") };
        let ptr = buf.as_ptr();
        assembler.recycle(buf);
        for packet in &packets {
            assert!(matches!(assembler.push(packet), Push::Nothing));
        }
        let Push::Frame(buf2) = assembler.push(&end) else { panic!("expected frame") };
        assert_eq!(buf2.as_ptr(), ptr);
    }
}
