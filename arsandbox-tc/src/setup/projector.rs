// AR Sandbox TC: the projector calibration's mathematics and ProjectorMatrix.dat (part 5, set-up).
// Copyright (C) 2026 the AR Sandbox TC authors. Port of CalibrateProjector.cpp of the AR Sandbox (Oliver Kreylos,
// GPL 2 or later), with the matrix file as Sandbox.cpp reads it.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use crate::geom::{mul, transform, transform_point, Mat4, Vec3};
use crate::log;
use nalgebra::SMatrix;
use std::io;
use std::path::Path;

/// Crosshairs across and up the projector image (`CalibrateProjector.cpp:175-176`).
pub const GRID: (usize, usize) = (4, 3);

/// One pair: where the crosshair was and where the disc's centre was (`CalibrateProjector::TiePoint`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TiePoint {
    /// Window pixels as OpenGL counts them: x from the left edge, y up from the bottom edge.
    pub projector: [f64; 2],
    /// Camera space.
    pub camera: Vec3,
}

#[derive(Clone, Debug)]
pub struct Calibration {
    /// Camera space to clip space, row-major: what ProjectorMatrix.dat holds.
    pub matrix: Mat4,
    /// Per tie point, the distance in window pixels between its crosshair and where `matrix` puts its disc.
    pub errors: Vec<f64>,
    pub rms: f64,
}

/// The centre of crosshair `index` (`CalibrateProjector::setTiePointIndex`), in `TiePoint::projector` pixels. Past
/// the end of the grid it starts again, for the round at the second height.
pub fn crosshair(index: usize, grid: (usize, usize), window: (u32, u32)) -> [f64; 2] {
    let (xi, yi) = (index % grid.0, index / grid.0 % grid.1);
    let x = (xi + 1) * window.0 as usize / (grid.0 + 1);
    let y = (yi + 1) * window.1 as usize / (grid.1 + 1);
    [x as f64 + 0.5, y as f64 + 0.5]
}

/// Where `matrix` puts camera-space `p`, in `TiePoint::projector` pixels of a window of size `window`.
pub fn project(matrix: &Mat4, window: (u32, u32), p: Vec3) -> [f64; 2] {
    let c = transform_point(matrix, p);
    [(c[0] + 1.0) * window.0 as f64 / 2.0, (c[1] + 1.0) * window.1 as f64 / 2.0]
}

/// The projector matrix from the tie points for a window of size `window` (`CalibrateProjector::calcCalibration`).
pub fn solve(points: &[TiePoint], window: (u32, u32)) -> Result<Calibration, String> {
    if points.len() < 6 {
        return Err(format!("{} points are too few: the projector matrix needs at least 6.", points.len()));
    }
    if window.0 == 0 || window.1 == 0 {
        return Err("The projector window has no size.".into());
    }
    if points.iter().any(|tp| !tp.projector.iter().chain(tp.camera.iter()).all(|v| v.is_finite())) {
        return Err("Some calibration points are not valid numbers. Start the set-up again.".into());
    }
    // Hartley isotropic normalization before forming normal equations: keeps condition number low even for 4K projectors.
    let n = points.len() as f64;
    let (mut pmx, mut pmy) = (0.0, 0.0);
    let (mut cmx, mut cmy, mut cmz) = (0.0, 0.0, 0.0);
    for tp in points {
        pmx += tp.projector[0];
        pmy += tp.projector[1];
        cmx += tp.camera[0];
        cmy += tp.camera[1];
        cmz += tp.camera[2];
    }
    (pmx, pmy) = (pmx / n, pmy / n);
    (cmx, cmy, cmz) = (cmx / n, cmy / n, cmz / n);
    let (mut pd, mut cd) = (0.0, 0.0);
    for tp in points {
        pd += (tp.projector[0] - pmx).hypot(tp.projector[1] - pmy);
        let (dx, dy, dz) = (tp.camera[0] - cmx, tp.camera[1] - cmy, tp.camera[2] - cmz);
        cd += (dx * dx + dy * dy + dz * dz).sqrt();
    }
    (pd, cd) = (pd / n, cd / n);
    if !(pd > 1e-12 && pd.is_finite() && cd > 1e-12 && cd.is_finite()) {
        return Err("The calibration points are too close together. Start the set-up again.".into());
    }
    let sp = std::f64::consts::SQRT_2 / pd;
    let sc = 3.0_f64.sqrt() / cd;

    // Each point gives two linear equations in the 12 entries of a normalized 3x4 homography; their least-squares system.
    let mut a = SMatrix::<f64, 12, 12>::zeros();
    for tp in points {
        let (px, py) = ((tp.projector[0] - pmx) * sp, (tp.projector[1] - pmy) * sp);
        let (ox, oy, oz) = ((tp.camera[0] - cmx) * sc, (tp.camera[1] - cmy) * sc, (tp.camera[2] - cmz) * sc);
        let eqs = [
            [ox, oy, oz, 1.0, 0.0, 0.0, 0.0, 0.0, -px * ox, -px * oy, -px * oz, -px],
            [0.0, 0.0, 0.0, 0.0, ox, oy, oz, 1.0, -py * ox, -py * oy, -py * oz, -py],
        ];
        for eq in &eqs {
            for i in 0..12 {
                for j in 0..12 {
                    a[(i, j)] += eq[i] * eq[j];
                }
            }
        }
    }
    let eig = a.symmetric_eigen();
    let k = eig.eigenvalues.iamin();
    let hn: [[f64; 4]; 3] = std::array::from_fn(|i| std::array::from_fn(|j| eig.eigenvectors[(i * 4 + j, k)]));
    // Unnormalize: H = T_p^-1 * H_norm * T_c.
    let inv_sp = 1.0 / sp;
    let tp_inv = [[inv_sp, 0.0, pmx], [0.0, inv_sp, pmy], [0.0, 0.0, 1.0]];
    let tc: Mat4 = [
        [sc, 0.0, 0.0, -sc * cmx],
        [0.0, sc, 0.0, -sc * cmy],
        [0.0, 0.0, sc, -sc * cmz],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let tmp: [[f64; 4]; 3] = std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|m| tp_inv[i][m] * hn[m][j]).sum()));
    let mut hom: [[f64; 4]; 3] = std::array::from_fn(|i| std::array::from_fn(|j| (0..4).map(|m| tmp[i][m] * tc[m][j]).sum()));

    // Scale it so that each point's weight is its positive distance from the projector.
    let weight = |o: Vec3| hom[2][3] + hom[2][0] * o[0] + hom[2][1] * o[1] + hom[2][2] * o[2];
    let negative = points.iter().filter(|tp| weight(tp.camera) < 0.0).count();
    if negative != 0 && negative != points.len() {
        return Err("The points do not fit one projector: some lie behind it. Start the set-up again.".into());
    }
    let mut w_len = (hom[2][0] * hom[2][0] + hom[2][1] * hom[2][1] + hom[2][2] * hom[2][2]).sqrt();
    if !(w_len > 1e-12 && w_len.is_finite()) {
        return Err("The points do not define a projector perspective. Start the set-up again.".into());
    }
    if negative > 0 {
        w_len = -w_len;
    }
    for v in hom.iter_mut().flatten() {
        *v /= w_len;
    }

    // The 4x4 projection: depth row -1, so z/w = -1/distance.
    let projection: Mat4 = [hom[0], hom[1], [0.0, 0.0, 0.0, -1.0], hom[2]];
    let (mut z_min, mut z_max) = (f64::INFINITY, f64::NEG_INFINITY);
    for tp in points {
        let pp = transform(&projection, [tp.camera[0], tp.camera[1], tp.camera[2], 1.0]);
        if !(pp[3].abs() > 1e-12 && pp[3].is_finite()) {
            return Err("A calibration point falls on the projector plane. Start the set-up again.".into());
        }
        let z = pp[2] / pp[3];
        z_min = z_min.min(z);
        z_max = z_max.max(z);
    }
    // Widened to cover half the nearest point's distance to twice the farthest's.
    let (z_min, z_max) = (z_min * 2.0, z_max * 0.5);
    let z_size = z_max - z_min;
    if !(z_size > 1e-12 && z_size.is_finite() && z_min.is_finite() && z_max.is_finite()) {
        return Err("The calibration points do not span a valid depth range. Start the set-up again.".into());
    }
    let inv_viewport: Mat4 = [
        [2.0 / window.0 as f64, 0.0, 0.0, -1.0],
        [0.0, 2.0 / window.1 as f64, 0.0, -1.0],
        [0.0, 0.0, 2.0 / z_size, -2.0 * z_min / z_size - 1.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let matrix = mul(&inv_viewport, &projection);

    let errors: Vec<f64> = points
        .iter()
        .map(|tp| {
            let q = project(&matrix, window, tp.camera);
            (q[0] - tp.projector[0]).hypot(q[1] - tp.projector[1])
        })
        .collect();
    let rms = (errors.iter().map(|e| e * e).sum::<f64>() / errors.len() as f64).sqrt();
    if !rms.is_finite() {
        return Err("The calibration could not produce a stable projector matrix. Start the set-up again.".into());
    }
    let (n, largest) = (points.len(), errors.iter().cloned().fold(0.0, f64::max));
    log::info(&format!(
        "projector calibration: {n} points, window {}x{}, RMS {rms:.3} px, largest {largest:.3}, z [{z_min}, {z_max}]",
        window.0, window.1
    ));
    Ok(Calibration { matrix, errors, rms })
}

/// Reads ProjectorMatrix.dat: 16 little-endian 64-bit floats, row by row (`Sandbox.cpp:421-427`).
pub fn read_matrix(path: &Path) -> io::Result<Mat4> {
    let b = std::fs::read(path)
        .map_err(|e| io::Error::new(e.kind(), format!("cannot read the projector matrix {}: {e}", path.display())))?;
    if b.len() != 128 {
        let msg = format!("{}: a projector matrix has 128 bytes, this file has {}", path.display(), b.len());
        return Err(io::Error::new(io::ErrorKind::InvalidData, msg));
    }
    let mut m = [[0.0; 4]; 4];
    for (k, c) in b.chunks_exact(8).enumerate() {
        m[k / 4][k % 4] = f64::from_le_bytes(c.try_into().unwrap());
    }
    Ok(m)
}

/// Writes ProjectorMatrix.dat, keeping the earlier one as the box set-up keeps its layouts (`dump::save_keeping_old`).
pub fn write_matrix(path: &Path, m: &Mat4) -> io::Result<()> {
    let mut bytes = [0u8; 128];
    for (k, v) in m.iter().flatten().enumerate() {
        bytes[k * 8..(k + 1) * 8].copy_from_slice(&v.to_le_bytes());
    }
    crate::dump::save_keeping_old(path, &bytes, "projector matrix", crate::dump::now())?;
    log::info(&format!("wrote the projector matrix {}", path.display()));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::{add, dot, scale};

    const WINDOW: (u32, u32) = (1024, 768);

    /// A projector 2 cm above the camera and a little to the side, tilted, 900 pixels focal length: camera space to
    /// window pixels as a 3x4 matrix.
    fn true_projector() -> [[f64; 4]; 3] {
        let (f, u0, v0) = (900.0, 512.0, 384.0);
        let (a, g) = (0.08f64, 0.03f64);
        let rx = [[1.0, 0.0, 0.0], [0.0, a.cos(), -a.sin()], [0.0, a.sin(), a.cos()]];
        let rz = [[g.cos(), -g.sin(), 0.0], [g.sin(), g.cos(), 0.0], [0.0, 0.0, 1.0]];
        let r: [Vec3; 3] = std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| rz[i][k] * rx[k][j]).sum()));
        let c = [6.0, -4.0, 2.0];
        let rows = [add(scale(r[0], f), scale(r[2], -u0)), add(scale(r[1], f), scale(r[2], -v0)), scale(r[2], -1.0)];
        rows.map(|row| [row[0], row[1], row[2], -dot(row, c)])
    }

    fn true_pixel(h: &[[f64; 4]; 3], p: Vec3) -> [f64; 2] {
        let r = h.map(|row| row[0] * p[0] + row[1] * p[1] + row[2] * p[2] + row[3]);
        [r[0] / r[2], r[1] / r[2]]
    }

    /// Two rounds of the default grid: the disc on the sand (z = -100), then 20 cm above it, where `h` puts it
    /// under each crosshair.
    fn pairs(h: &[[f64; 4]; 3]) -> Vec<TiePoint> {
        (0..2 * GRID.0 * GRID.1)
            .map(|i| {
                let p = crosshair(i, GRID, WINDOW);
                let z = if i < GRID.0 * GRID.1 { -100.0 } else { -80.0 };
                // The two equations of h's rows for this pixel, solved for x and y at height z.
                let r: [[f64; 4]; 2] = [0, 1].map(|k| std::array::from_fn(|j| h[k][j] - p[k] * h[2][j]));
                let b = r.map(|r| -(r[2] * z + r[3]));
                let det = r[0][0] * r[1][1] - r[0][1] * r[1][0];
                let x = (b[0] * r[1][1] - r[0][1] * b[1]) / det;
                let y = (r[0][0] * b[1] - b[0] * r[1][0]) / det;
                TiePoint { projector: p, camera: [x, y, z] }
            })
            .collect()
    }

    fn miss(m: &Mat4, tp: &TiePoint) -> f64 {
        let q = project(m, WINDOW, tp.camera);
        (q[0] - tp.projector[0]).hypot(q[1] - tp.projector[1])
    }

    #[test]
    fn crosshairs_as_calibrate_projector_places_them() {
        assert_eq!(crosshair(0, GRID, WINDOW), [204.5, 192.5]);
        assert_eq!(crosshair(3, GRID, WINDOW), [819.5, 192.5]);
        assert_eq!(crosshair(6, GRID, WINDOW), [614.5, 384.5]);
        assert_eq!(crosshair(11, GRID, WINDOW), [819.5, 576.5]);
        assert_eq!(crosshair(12, GRID, WINDOW), crosshair(0, GRID, WINDOW));
    }

    #[test]
    fn exact_pairs_map_back_within_a_hundredth_of_a_pixel() {
        let h = true_projector();
        let pts = pairs(&h);
        let cal = solve(&pts, WINDOW).unwrap();
        for tp in &pts {
            assert!(miss(&cal.matrix, tp) < 0.01, "{tp:?}: {}", miss(&cal.matrix, tp));
            let z = transform_point(&cal.matrix, tp.camera)[2];
            assert!(z > -1.0 && z < 1.0, "{z}");
        }
        assert!(cal.rms < 0.01 && cal.errors.len() == pts.len());
        // Two heights fix the matrix at every height, not only at the two.
        let off = TiePoint { projector: true_pixel(&h, [10.0, 5.0, -90.0]), camera: [10.0, 5.0, -90.0] };
        assert!(miss(&cal.matrix, &off) < 0.01);
    }

    #[test]
    fn noisy_pairs_map_back_within_the_noise() {
        const LEVEL: f64 = 2.0;
        let exact = pairs(&true_projector());
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut noise = || {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            ((seed >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0) * LEVEL
        };
        let noisy: Vec<TiePoint> = exact
            .iter()
            .map(|tp| TiePoint { projector: [tp.projector[0] + noise(), tp.projector[1] + noise()], camera: tp.camera })
            .collect();
        let cal = solve(&noisy, WINDOW).unwrap();
        for tp in &exact {
            assert!(miss(&cal.matrix, tp) < LEVEL, "{tp:?}: {}", miss(&cal.matrix, tp));
        }
        assert!(cal.rms > 0.1 * LEVEL && cal.rms < LEVEL * std::f64::consts::SQRT_2, "{}", cal.rms);
    }

    #[test]
    fn refuses_too_few_points() {
        let pts = pairs(&true_projector());
        assert!(solve(&pts[..5], WINDOW).is_err());
        assert!(solve(&pts, (0, 768)).is_err());
    }

    #[test]
    fn handles_4k_window_and_degenerate_inputs() {
        // 4K projector coordinates stress unnormalized DLT; Hartley normalization stays sub-pixel accurate.
        let (f, u0, v0) = (3200.0, 1920.0, 1080.0);
        let h = [[f, 0.0, -u0, 6.0 * f], [0.0, f, -v0, -4.0 * f], [0.0, 0.0, -1.0, 2.0]];
        let win4k = (3840, 2160);
        let pts: Vec<TiePoint> = (0..2 * GRID.0 * GRID.1)
            .map(|i| {
                let p = crosshair(i, GRID, win4k);
                let z = if i < GRID.0 * GRID.1 { -100.0 } else { -80.0 };
                let r: [[f64; 4]; 2] = [0, 1].map(|k| std::array::from_fn(|j| h[k][j] - p[k] * h[2][j]));
                let b = r.map(|r| -(r[2] * z + r[3]));
                let det = r[0][0] * r[1][1] - r[0][1] * r[1][0];
                TiePoint { projector: p, camera: [(b[0] * r[1][1] - r[0][1] * b[1]) / det, (r[0][0] * b[1] - b[0] * r[1][0]) / det, z] }
            })
            .collect();
        let cal = solve(&pts, win4k).unwrap();
        assert!(cal.rms < 0.01, "4K RMS {}", cal.rms);

        let same = vec![TiePoint { projector: [100.0, 100.0], camera: [0.0, 0.0, -100.0] }; 6];
        assert!(solve(&same, WINDOW).is_err());
        let mut bad = pts[..6].to_vec();
        bad[0].camera[0] = f64::NAN;
        assert!(solve(&bad, win4k).is_err());
    }

    #[test]
    fn matrix_file_round_trip_keeps_the_old_file() {
        let dir = std::env::temp_dir().join(format!("tc-projector-matrix-{}", std::process::id()));
        let p = dir.join("ProjectorMatrix.dat");
        let a = solve(&pairs(&true_projector()), WINDOW).unwrap().matrix;
        write_matrix(&p, &a).unwrap();
        assert_eq!(read_matrix(&p).unwrap(), a);
        write_matrix(&p, &crate::geom::IDENTITY).unwrap();
        assert_eq!(read_matrix(&p).unwrap(), crate::geom::IDENTITY);
        let kept: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|q| q.to_string_lossy().contains("ProjectorMatrix.dat.bak-"))
            .collect();
        assert_eq!(kept.len(), 1);
        assert_eq!(read_matrix(&kept[0]).unwrap(), a);
        assert!(!dir.join("ProjectorMatrix.dat.tmp").exists());
        std::fs::write(&p, [0u8; 127]).unwrap();
        assert!(read_matrix(&p).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn reads_g0_maui_matrix() {
        // G0's maui-matrix.dat, byte for byte (sha256 944e77c0...915a, docs/results/G0-2026-12-20.md), which the C++
        // sandbox read for the G0 reference pictures.
        const G0: [u64; 16] = [
            0x3F942850A142850A, 0x0000000000000000, 0x0000000000000000, 0x8000000000000000,
            0x0000000000000000, 0x3F9AE06B81AE06B8, 0x0000000000000000, 0x8000000000000000,
            0x0000000000000000, 0x0000000000000000, 0x3F947AE147AE147B, 0x4000000000000000,
            0x0000000000000000, 0x0000000000000000, 0x0000000000000000, 0x3FF0000000000000,
        ];
        let bytes: Vec<u8> = G0.iter().flat_map(|v| v.to_le_bytes()).collect();
        let dir = std::env::temp_dir().join(format!("tc-projector-g0-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("maui-matrix.dat");
        std::fs::write(&p, &bytes).unwrap();
        let m = read_matrix(&p).unwrap();
        assert_eq!((m[0][0], m[1][1]), (1.0 / 50.8, 1.0 / 38.1));
        assert_eq!((m[2], m[3]), ([0.0, 0.0, 0.02, 2.0], [0.0, 0.0, 0.0, 1.0]));
        // The maui box's upper-right corner on the sand lands in the window's corner.
        let q = project(&m, WINDOW, [50.8, 38.1, -100.0]);
        assert!((q[0] - 1024.0).abs() < 1e-9 && (q[1] - 768.0).abs() < 1e-9, "{q:?}");
        // Written back by TC, it is the same bytes.
        let back = dir.join("ProjectorMatrix.dat");
        write_matrix(&back, &m).unwrap();
        assert_eq!(std::fs::read(&back).unwrap(), bytes);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
