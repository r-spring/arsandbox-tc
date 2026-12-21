// AR Sandbox TC: Kinect v1 intrinsics and depth correction files.
// Copyright (C) 2026 the AR Sandbox TC authors. Port of Kinect/Camera.cpp, Kinect/FrameSource.cpp and
// KinectUtil.cpp from Kreylos's Kinect package (kinect-5.1-fe8d8e0, GPL 2 or later).
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use super::super::{DepthCorrection, PixelCorrection};
use crate::geom::{Mat4, IDENTITY};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

pub const INTRINSICS_BYTES: usize = 256;

pub fn write_intrinsics(path: &Path, depth: &Mat4) -> io::Result<()> {
    if let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }

    let mut bytes = [0; INTRINSICS_BYTES];
    for (chunk, value) in bytes.chunks_exact_mut(8).zip(depth.iter().chain(&IDENTITY).flatten()) {
        chunk.copy_from_slice(&value.to_le_bytes());
    }
    fs::write(path, bytes)
}

pub fn read_intrinsics(path: &Path) -> io::Result<Mat4> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take((INTRINSICS_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() != INTRINSICS_BYTES {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "The intrinsics file must be 256 bytes."));
    }

    let mut depth = [[0.0; 4]; 4];
    for (value, chunk) in depth.iter_mut().flatten().zip(bytes[..INTRINSICS_BYTES / 2].chunks_exact(8)) {
        *value = f64::from_le_bytes(chunk.try_into().unwrap());
    }
    if !depth.iter().flatten().all(|v| v.is_finite()) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "The intrinsics file holds numbers that are not finite."));
    }
    Ok(depth)
}

pub fn find_file(name: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    dirs.iter().map(|dir| dir.join(name)).find(|path| path.is_file())
}

/// The program's folder, the C++ program's calibration folders, then the settings folder.
pub fn search_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)).into_iter().collect();
    dirs.extend(crate::platform::CPP_CALIBRATION_DIRS.iter().map(PathBuf::from));
    dirs.push(crate::platform::settings_dir());
    dirs
}

pub fn parse_depth_correction(bytes: &[u8]) -> io::Result<DepthCorrection> {
    if bytes.len() < 12 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "The depth correction header is incomplete."));
    }
    let degree = u32::from_le_bytes(bytes[..4].try_into().unwrap());
    let segments = [
        u32::from_le_bytes(bytes[4..8].try_into().unwrap()),
        u32::from_le_bytes(bytes[8..12].try_into().unwrap()),
    ];
    let columns = u64::from(segments[0]) + u64::from(degree);
    let rows = u64::from(segments[1]) + u64::from(degree);
    let pairs = bytes[12..].chunks_exact(8);
    let count = rows
        .checked_mul(columns)
        .filter(|&count| count <= pairs.len() as u64)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "The depth correction control points are incomplete."))?;
    let mut control_points = Vec::with_capacity(count as usize);
    for pair in pairs.take(count as usize) {
        let scale = f32::from_le_bytes(pair[..4].try_into().unwrap());
        let offset = f32::from_le_bytes(pair[4..].try_into().unwrap());
        if !scale.is_finite() || !offset.is_finite() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "The depth correction holds numbers that are not finite."));
        }
        control_points.push(PixelCorrection { scale, offset });
    }
    Ok(DepthCorrection { degree, segments, control_points })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intrinsics_round_trip() {
        let dir = std::env::temp_dir().join(format!("arsandbox-tc-{}-{}", std::process::id(), "intrinsics-round-trip"));
        let path = dir.join("nested").join("IntrinsicParameters-test.dat");
        let depth = [
            [0.125, 0.25, 0.5, 1.0],
            [2.0, 3.0, 4.0, 5.0],
            [6.0, 7.0, 8.0, -9.0],
            [10.0, 11.0, 12.0, 13.0],
        ];
        write_intrinsics(&path, &depth).unwrap();
        let got = read_intrinsics(&path);
        let bytes = fs::read(&path).unwrap();
        fs::remove_dir_all(dir).unwrap();

        assert_eq!(got.unwrap(), depth);
        assert_eq!(bytes.len(), 256);
        let color: Vec<_> = bytes[128..]
            .chunks_exact(8)
            .map(|chunk| f64::from_le_bytes(chunk.try_into().unwrap()))
            .collect();
        assert_eq!(color, [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn read_rejects_wrong_length() {
        let dir = std::env::temp_dir().join(format!("arsandbox-tc-{}-{}", std::process::id(), "intrinsics-wrong-length"));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("IntrinsicParameters-test.dat");
        fs::write(&path, [0; 255]).unwrap();
        let short = read_intrinsics(&path);
        fs::write(&path, [0; 257]).unwrap();
        let long = read_intrinsics(&path);
        fs::remove_dir_all(dir).unwrap();

        assert_eq!(short.unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert_eq!(long.unwrap_err().kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn find_file_takes_first_dir() {
        let dir = std::env::temp_dir().join(format!("arsandbox-tc-{}-{}", std::process::id(), "intrinsics-find-file"));
        let dirs = [dir.join("first"), dir.join("second")];
        let name = "IntrinsicParameters-test.dat";
        let first = dirs[0].join(name);
        let second = dirs[1].join(name);
        fs::create_dir_all(&first).unwrap();
        fs::create_dir_all(&dirs[1]).unwrap();
        fs::write(&second, []).unwrap();
        let second_match = find_file(name, &dirs);
        fs::remove_dir(&first).unwrap();
        fs::write(&first, []).unwrap();
        let first_match = find_file(name, &dirs);
        fs::remove_dir_all(dir).unwrap();

        assert_eq!(second_match, Some(second));
        assert_eq!(first_match, Some(first));
    }

    #[test]
    fn parse_depth_correction_reads_control_points() {
        let mut bytes = Vec::new();
        for value in [1u32, 2, 3] {
            bytes.extend(value.to_le_bytes());
        }
        let points: Vec<_> = (0..12)
            .map(|index| PixelCorrection { scale: 1.0 + index as f32 * 0.125, offset: -0.5 - index as f32 })
            .collect();
        for point in &points {
            bytes.extend(point.scale.to_le_bytes());
            bytes.extend(point.offset.to_le_bytes());
        }

        assert_eq!(bytes.len(), 108);
        let parsed = parse_depth_correction(&bytes).unwrap();
        assert_eq!(parsed.degree, 1);
        assert_eq!(parsed.segments, [2, 3]);
        assert_eq!(parsed.control_points, points);
        assert_eq!(parse_depth_correction(&bytes[..107]).unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert_eq!(parse_depth_correction(&bytes[..11]).unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert_eq!(parse_depth_correction(&[0xff; 12]).unwrap_err().kind(), io::ErrorKind::InvalidData);

        bytes.extend([0xff; 9]);
        assert_eq!(parse_depth_correction(&bytes).unwrap().control_points, points);
    }
}
