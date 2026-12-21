// AR Sandbox TC: recorded depth streams (`<prefix>.depth`, written by Kreylos's FrameSaver and tools/synth-kinect).
// Copyright (C) 2026 the AR Sandbox TC authors. Port of Kinect/FileFrameSource.cpp, Kinect/DepthFrameReader.cpp and
// Kinect/HilbertCurve.cpp from Kreylos's Kinect package (kinect-5.1-fe8d8e0, GPL 2 or later).
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use super::{DepthCorrection, DepthSource, Intrinsics, LensDistortion, PixelCorrection, RawFrame, INVALID_DEPTH};
use std::fs::File;
use std::io::{self, BufReader, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

fn bad(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.into())
}

struct Le<R: Read>(R);

impl<R: Read> Le<R> {
    fn u8(&mut self) -> io::Result<u8> {
        let mut b = [0u8; 1];
        self.0.read_exact(&mut b)?;
        Ok(b[0])
    }
    fn u32(&mut self) -> io::Result<u32> {
        let mut b = [0u8; 4];
        self.0.read_exact(&mut b)?;
        Ok(u32::from_le_bytes(b))
    }
    fn f32(&mut self) -> io::Result<f32> {
        Ok(f32::from_bits(self.u32()?))
    }
    fn f64(&mut self) -> io::Result<f64> {
        let mut b = [0u8; 8];
        self.0.read_exact(&mut b)?;
        Ok(f64::from_le_bytes(b))
    }
    fn skip(&mut self, n: u64) -> io::Result<()> {
        let got = io::copy(&mut (&mut self.0).take(n), &mut io::sink())?;
        if got != n {
            return Err(bad("file ends inside its header"));
        }
        Ok(())
    }
}

/// Offsets of a `w` by `h` array in Hilbert curve order (`Kinect::HilbertCurve`).
pub fn hilbert_offsets(w: usize, h: usize) -> Vec<u32> {
    const TEMPLATE: [[[usize; 3]; 4]; 2] =
        [[[0, 0, 1], [2, 0, 0], [3, 0, 0], [1, 3, 1]], [[0, 0, 0], [1, 0, 1], [3, 0, 1], [2, 3, 0]]];
    fn rec(w: usize, h: usize, pos: (usize, usize), size: usize, entry: usize, flip: usize, out: &mut Vec<u32>) {
        if size == 1 {
            if pos.0 < w && pos.1 < h {
                out.push((pos.1 * w + pos.0) as u32);
            }
            return;
        }
        let half = size >> 1;
        for t in &TEMPLATE[flip] {
            let child = t[0] ^ entry;
            let p = (pos.0 + if child & 1 != 0 { half } else { 0 }, pos.1 + if child & 2 != 0 { half } else { 0 });
            rec(w, h, p, half, t[1] ^ entry, t[2], out);
        }
    }
    let mut size = 1;
    while size < w || size < h {
        size <<= 1;
    }
    let mut out = Vec::with_capacity(w * h);
    rec(w, h, (0, 0), size, 0, 0, &mut out);
    out
}

/// Lossless depth frames: Hilbert-ordered spans, Huffman-coded deltas (`Kinect::DepthFrameReader`).
pub struct DepthFrameReader<R: Read> {
    src: Le<R>,
    width: usize,
    height: usize,
    hilbert: Vec<u32>,
    delta_leaves: u32,
    delta_nodes: Vec<(u32, u32)>,
    span_leaves: u32,
    span_nodes: Vec<(u32, u32)>,
    bits: u32,
    bits_left: u8,
}

impl<R: Read> DepthFrameReader<R> {
    fn new(mut src: Le<R>) -> io::Result<Self> {
        let width = src.u32()? as usize;
        let height = src.u32()? as usize;
        if width == 0 || height == 0 || width > 4096 || height > 4096 {
            return Err(bad(format!("implausible frame size {width} by {height}")));
        }
        let tree = |src: &mut Le<R>| -> io::Result<(u32, Vec<(u32, u32)>)> {
            let leaves = src.u32()?;
            if !(2..=1 << 16).contains(&leaves) {
                return Err(bad("bad Huffman tree"));
            }
            let mut nodes = Vec::with_capacity(leaves as usize - 1);
            for _ in 0..leaves - 1 {
                let l = src.u32()?;
                let r = src.u32()?;
                if l > 2 * leaves - 2 || r > 2 * leaves - 2 {
                    return Err(bad("bad Huffman tree"));
                }
                nodes.push((l, r));
            }
            Ok((leaves, nodes))
        };
        let (delta_leaves, delta_nodes) = tree(&mut src)?;
        let (span_leaves, span_nodes) = tree(&mut src)?;
        Ok(DepthFrameReader {
            src,
            width,
            height,
            hilbert: hilbert_offsets(width, height),
            delta_leaves,
            delta_nodes,
            span_leaves,
            span_nodes,
            bits: 0,
            bits_left: 0,
        })
    }

    #[inline(always)]
    fn next_bit(src: &mut Le<R>, bits: &mut u32, bits_left: &mut u8) -> io::Result<u32> {
        if *bits_left == 0 {
            *bits = src.u32()?;
            *bits_left = 32;
        }
        let b = *bits >> 31;
        *bits <<= 1;
        *bits_left -= 1;
        Ok(b)
    }

    #[inline]
    fn decode_sym(src: &mut Le<R>, bits: &mut u32, bits_left: &mut u8, leaves: u32, nodes: &[(u32, u32)]) -> io::Result<u32> {
        let mut v = 2 * leaves - 2;
        let mut steps = 0u32;
        while v >= leaves {
            if steps >= leaves {
                return Err(bad("cyclic Huffman tree"));
            }
            let n = nodes[(v - leaves) as usize];
            v = if Self::next_bit(src, bits, bits_left)? != 0 { n.1 } else { n.0 };
            steps += 1;
        }
        Ok(v)
    }

    /// Decodes the next frame into `data`, reusing its allocation; returns `Ok(None)` at EOF.
    pub fn next_frame_into(&mut self, data: &mut Vec<u16>) -> io::Result<Option<f64>> {
        let mut ts = [0u8; 8];
        match self.src.0.read(&mut ts[..1])? {
            0 => return Ok(None),
            _ => self.src.0.read_exact(&mut ts[1..])?,
        }
        let time = f64::from_le_bytes(ts);
        let n = self.width * self.height;
        if data.len() != n {
            data.resize(n, INVALID_DEPTH);
        }
        let (src, hilbert) = (&mut self.src, &self.hilbert);
        let (delta_leaves, delta_nodes) = (self.delta_leaves, self.delta_nodes.as_slice());
        let (span_leaves, span_nodes) = (self.span_leaves, self.span_nodes.as_slice());
        let mut bits = self.bits;
        let mut bits_left = self.bits_left;
        let mut i = 0usize;
        while i < n {
            if Self::next_bit(src, &mut bits, &mut bits_left)? != 0 {
                let mut value = 0u32;
                if bits_left >= 11 {
                    value = bits >> 21;
                    bits <<= 11;
                    bits_left -= 11;
                } else {
                    for _ in 0..11 {
                        value = (value << 1) | Self::next_bit(src, &mut bits, &mut bits_left)?;
                    }
                }
                loop {
                    data[hilbert[i] as usize] = value as u16;
                    i += 1;
                    let delta = Self::decode_sym(src, &mut bits, &mut bits_left, delta_leaves, delta_nodes)?;
                    if delta == 0 {
                        break;
                    }
                    if i >= n {
                        return Err(bad("depth frame overruns its size"));
                    }
                    value = value.wrapping_add(delta).wrapping_sub(16);
                }
            } else {
                let span = Self::decode_sym(src, &mut bits, &mut bits_left, span_leaves, span_nodes)? as usize + 1;
                if span > n - i {
                    return Err(bad("depth frame overruns its size"));
                }
                for &off in &hilbert[i..i + span] {
                    data[off as usize] = INVALID_DEPTH;
                }
                i += span;
            }
        }
        self.bits = bits;
        self.bits_left = 0; // frames start at a 32-bit word boundary
        Ok(Some(time))
    }

    /// The next frame, or `None` at the end of the stream.
    pub fn next_frame(&mut self) -> io::Result<Option<RawFrame>> {
        let mut data = Vec::new();
        let Some(time) = self.next_frame_into(&mut data)? else {
            return Ok(None);
        };
        Ok(Some(RawFrame { width: self.width, height: self.height, time, data }))
    }
}

/// An open `.depth` stream: its header and a reader positioned at the first frame.
pub struct DepthFile {
    pub intrinsics: Intrinsics,
    pub correction: Option<DepthCorrection>,
    pub reader: DepthFrameReader<BufReader<File>>,
}

impl DepthFile {
    pub fn reader_size(&self) -> (usize, usize) {
        (self.reader.width, self.reader.height)
    }

    /// Opens `<prefix>.depth` (the `.color` file is not needed: nothing in the sandbox uses colour).
    pub fn open(prefix: &str) -> io::Result<DepthFile> {
        let path = format!("{prefix}.depth");
        let f = File::open(&path).map_err(|e| io::Error::new(e.kind(), format!("cannot open {path}: {e}")))?;
        Self::from_reader(BufReader::with_capacity(64 * 1024, f)).map_err(|e| io::Error::new(e.kind(), format!("{path}: {e}")))
    }

    fn from_reader(r: BufReader<File>) -> io::Result<DepthFile> {
        let mut src = Le(r);
        let version = src.u32()?;
        if !(1..=6).contains(&version) {
            return Err(bad(format!("unknown depth file format version {version}")));
        }
        let mut correction = None;
        if version >= 4 {
            let degree = src.u32()?;
            let segments = [src.u32()?, src.u32()?];
            let n = (segments[1] as u64 + degree as u64).saturating_mul(segments[0] as u64 + degree as u64);
            if n > 1 << 20 {
                return Err(bad("implausible depth correction size"));
            }
            let mut control_points = Vec::with_capacity(n as usize);
            for _ in 0..n {
                control_points.push(PixelCorrection { scale: src.f32()?, offset: src.f32()? });
            }
            let c = DepthCorrection { degree, segments, control_points };
            if c.is_valid() {
                correction = Some(c);
            }
        } else if version >= 2 && src.u8()? != 0 {
            let w = src.u32()? as u64;
            let h = src.u32()? as u64;
            let skip = w.checked_mul(h).and_then(|n| n.checked_mul(8)).filter(|_| w <= 4096 && h <= 4096).ok_or_else(|| bad("implausible depth correction size"))?;
            src.skip(skip)?;
        }
        if version >= 3 && src.u8()? != 0 {
            return Err(bad("lossy (Theora) depth streams are not supported"));
        }
        let mut dist = LensDistortion::default();
        if version >= 5 {
            for i in 0..5 {
                dist.0[i] = src.f64()?;
            }
            if version >= 6 {
                for i in 5..8 {
                    dist.0[i] = src.f64()?;
                }
            }
            for i in 8..10 {
                dist.0[i] = src.f64()?;
            }
        }
        let mut m = [[0.0; 4]; 4];
        for row in &mut m {
            for v in row.iter_mut() {
                *v = src.f64()?;
            }
        }
        src.skip(8 * 8)?; // extrinsic parameters: translation, rotation quaternion, scaling; unused
        let reader = DepthFrameReader::new(src)?;
        Ok(DepthFile { intrinsics: Intrinsics { depth_projection: m, depth_lens_distortion: dist }, correction, reader })
    }
}

/// Plays a recorded stream in real time on its own thread (`FileFrameSource::depthStreamingThreadMethod`).
pub struct FileSource {
    prefix: String,
    size: (usize, usize),
    intrinsics: Intrinsics,
    correction: Option<Vec<PixelCorrection>>,
    file: Option<DepthFile>,
    running: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl FileSource {
    pub fn open(prefix: &str) -> io::Result<FileSource> {
        let file = DepthFile::open(prefix)?;
        let size = (file.reader.width, file.reader.height);
        let correction = file.correction.as_ref().map(|c| c.per_pixel(size.0, size.1));
        Ok(FileSource {
            prefix: prefix.to_string(),
            size,
            intrinsics: file.intrinsics.clone(),
            correction,
            file: Some(file),
            running: Arc::new(AtomicBool::new(false)),
            thread: None,
        })
    }

    /// The stream for lock-step use (one frame per drawn frame); the source does not stream afterwards.
    pub fn take_reader(&mut self) -> Option<DepthFile> {
        self.file.take()
    }
}

impl DepthSource for FileSource {
    fn size(&self) -> (usize, usize) {
        self.size
    }
    fn intrinsics(&self) -> Intrinsics {
        self.intrinsics.clone()
    }
    fn pixel_correction(&self) -> Option<Vec<PixelCorrection>> {
        self.correction.clone()
    }
    fn describe(&self) -> String {
        format!("recorded stream {}", self.prefix)
    }
    fn start(&mut self, mut sink: Box<dyn FnMut(RawFrame) + Send>) {
        let Some(mut file) = self.file.take() else { return };
        self.running.store(true, Ordering::SeqCst);
        let running = self.running.clone();
        let prefix = self.prefix.clone();
        self.thread = Some(std::thread::spawn(move || {
            let start = Instant::now();
            while running.load(Ordering::SeqCst) {
                match file.reader.next_frame() {
                    Ok(Some(frame)) => {
                        let Ok(due) = Duration::try_from_secs_f64(frame.time.max(0.0)) else {
                            log::warn(&format!("Stopped playing {prefix}.depth: a frame time of {} s", frame.time));
                            break;
                        };
                        while running.load(Ordering::SeqCst) {
                            let now = start.elapsed();
                            if now >= due {
                                break;
                            }
                            std::thread::sleep((due - now).min(Duration::from_millis(50)));
                        }
                        sink(frame);
                    }
                    Ok(None) => break,
                    Err(e) => {
                        log::warn(&format!("Stopped playing {prefix}.depth: {e}"));
                        break;
                    }
                }
            }
        }));
    }
    fn stop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for FileSource {
    fn drop(&mut self) {
        self.stop();
    }
}

use crate::log;

#[cfg(test)]
mod tests {
    use super::*;

    /// A version 6 file of 2 by 2 pixels: lens values 0.5 to 9.5, matrix values 100 to 115, a degree 1 correction,
    /// both Huffman trees two leaves, and one frame: 1000 and 985 in a run, then a span of two without a reading.
    fn tiny_v6() -> Vec<u8> {
        let mut b = Vec::new();
        let u = |b: &mut Vec<u8>, v: u32| b.extend(v.to_le_bytes());
        let f = |b: &mut Vec<u8>, v: f64| b.extend(v.to_le_bytes());
        for v in [6, 1, 1, 1] {
            u(&mut b, v); // version, degree, segments
        }
        for k in 0..4 {
            b.extend((k as f32).to_le_bytes());
            b.extend((k as f32 * 10.0).to_le_bytes());
        }
        b.push(0); // not lossy
        (0..10).for_each(|i| f(&mut b, i as f64 + 0.5));
        (0..16).for_each(|i| f(&mut b, 100.0 + i as f64));
        (0..8).for_each(|_| f(&mut b, 0.0)); // extrinsics
        for v in [2, 2, 2, 0, 1, 2, 0, 1] {
            u(&mut b, v); // size, delta tree, span tree
        }
        f(&mut b, 0.25);
        // 1, 1000 in 11 bits, delta leaf 1 (-15), delta leaf 0 (end), then a span: 0, span leaf 1 (two pixels).
        u(&mut b, 0b1011_1110_1000_1001 << 16);
        b
    }

    #[test]
    fn a_tiny_file_reads_back_and_a_cut_one_fails() {
        let dir = std::env::temp_dir().join(format!("arsandbox-tc-depth-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let prefix = dir.join("tiny").to_string_lossy().into_owned();
        let bytes = tiny_v6();
        std::fs::write(format!("{prefix}.depth"), &bytes).unwrap();
        let mut file = DepthFile::open(&prefix).unwrap();
        assert_eq!(file.intrinsics.depth_lens_distortion.0, [0.5, 1.5, 2.5, 3.5, 4.5, 5.5, 6.5, 7.5, 8.5, 9.5]);
        assert_eq!(file.intrinsics.depth_projection[1], [104.0, 105.0, 106.0, 107.0]);
        let c = file.correction.as_ref().unwrap();
        assert_eq!((c.degree, c.segments, c.control_points[3].offset), (1, [1, 1], 30.0));
        let frame = file.reader.next_frame().unwrap().unwrap();
        assert_eq!((frame.time, frame.data), (0.25, vec![1000, INVALID_DEPTH, 985, INVALID_DEPTH]));
        assert!(file.reader.next_frame().unwrap().is_none());

        std::fs::write(format!("{prefix}.depth"), &bytes[..bytes.len() - 2]).unwrap();
        let mut cut = DepthFile::open(&prefix).unwrap();
        assert!(cut.reader.next_frame().is_err());

        std::fs::write(format!("{prefix}.depth"), &bytes).unwrap();
        let mut f2 = DepthFile::open(&prefix).unwrap();
        let mut buf = Vec::with_capacity(4);
        let ptr = buf.as_ptr();
        assert!(f2.reader.next_frame_into(&mut buf).unwrap().is_some());
        assert_eq!(buf, vec![1000, INVALID_DEPTH, 985, INVALID_DEPTH]);
        assert_eq!(buf.as_ptr(), ptr);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn cyclic_huffman_tree_errors_instead_of_hanging() {
        let mut b = tiny_v6();
        // Delta tree starts right after width(4)+height(4)+leaves(4) before the final frame(12 bytes) and span tree(12 bytes).
        let delta_l = b.len() - 12 - 12 - 8;
        b[delta_l..delta_l + 4].copy_from_slice(&2u32.to_le_bytes()); // root node 2 points to itself
        let mut reader = DepthFrameReader::new(Le(std::io::Cursor::new(&b[b.len() - 12 - 12 - 20..]))).unwrap();
        assert!(reader.next_frame().is_err());
    }

    #[test]
    fn hilbert_covers_every_pixel_once() {
        for (w, h) in [(1, 1), (3, 5), (512, 424), (640, 480)] {
            let mut o = hilbert_offsets(w, h);
            assert_eq!(o.len(), w * h);
            o.sort_unstable();
            assert!(o.iter().enumerate().all(|(i, v)| *v as usize == i));
        }
    }

    #[test]
    fn hilbert_steps_are_neighbours() {
        let o = hilbert_offsets(8, 8);
        for p in o.windows(2) {
            let (a, b) = (p[0] as i32, p[1] as i32);
            assert_eq!((a % 8 - b % 8).abs() + (a / 8 - b / 8).abs(), 1);
        }
    }
}
