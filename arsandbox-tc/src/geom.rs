// AR Sandbox TC: small double-precision geometry, written to repeat Vrui's arithmetic order exactly.
// Copyright (C) 2026 the AR Sandbox TC authors. Ported from Vrui's Geometry library (Oliver Kreylos, GPL 2 or later).
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

pub type Vec3 = [f64; 3];
/// Row-major 4x4 matrix: `m[row][col]`, as Vrui's `Geometry::Matrix`.
pub type Mat4 = [[f64; 4]; 4];

pub const IDENTITY: Mat4 = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];

pub fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub fn add(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
pub fn scale(a: Vec3, s: f64) -> Vec3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
pub fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
pub fn mag(a: Vec3) -> f64 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}
pub fn mid(a: Vec3, b: Vec3) -> Vec3 {
    [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5, (a[2] + b[2]) * 0.5]
}
pub fn dist(a: Vec3, b: Vec3) -> f64 {
    mag(sub(a, b))
}

/// Points `p` with `normal . p == offset`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plane {
    pub normal: Vec3,
    pub offset: f64,
}

impl Plane {
    pub fn normalize(&mut self) {
        let len = mag(self.normal);
        for c in &mut self.normal {
            *c /= len;
        }
        self.offset /= len;
    }
    pub fn project(&self, p: Vec3) -> Vec3 {
        let f = (dot(p, self.normal) - self.offset) / dot(self.normal, self.normal);
        sub(p, scale(self.normal, f))
    }
}

/// `m^T * v`, summed in Vrui's order.
pub fn transpose_multiply(m: &Mat4, v: [f64; 4]) -> [f64; 4] {
    let mut r = [0.0; 4];
    for (j, rj) in r.iter_mut().enumerate() {
        let mut c = 0.0;
        for (i, vi) in v.iter().enumerate() {
            c += m[i][j] * vi;
        }
        *rj = c;
    }
    r
}

pub fn mul(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut r = [[0.0; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            let mut c = 0.0;
            for k in 0..4 {
                c += a[i][k] * b[k][j];
            }
            r[i][j] = c;
        }
    }
    r
}

pub fn transform(m: &Mat4, v: [f64; 4]) -> [f64; 4] {
    let mut r = [0.0; 4];
    for i in 0..4 {
        r[i] = m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2] + m[i][3] * v[3];
    }
    r
}

/// Projective point transform with division by w.
pub fn transform_point(m: &Mat4, p: Vec3) -> Vec3 {
    let r = transform(m, [p[0], p[1], p[2], 1.0]);
    [r[0] / r[3], r[1] / r[3], r[2] / r[3]]
}

/// Inverse by Gauss-Jordan elimination with partial pivoting, as Vrui's `Geometry::invert`.
pub fn invert(m: &Mat4) -> Option<Mat4> {
    let mut a = *m;
    let mut r = IDENTITY;
    for col in 0..4 {
        let mut piv = col;
        for row in col + 1..4 {
            if a[row][col].abs() > a[piv][col].abs() {
                piv = row;
            }
        }
        if !a[piv][col].is_finite() || a[piv][col] == 0.0 {
            return None;
        }
        a.swap(col, piv);
        r.swap(col, piv);
        let d = a[col][col];
        for j in 0..4 {
            a[col][j] /= d;
            r[col][j] /= d;
        }
        for row in 0..4 {
            if row != col {
                let f = a[row][col];
                for j in 0..4 {
                    a[row][j] -= a[col][j] * f;
                    r[row][j] -= r[col][j] * f;
                }
            }
        }
    }
    Some(r)
}

/// All numbers in a line such as `(0.0, 0.0, 1.0), -100.0000` (Vrui's value-coder syntax).
pub fn parse_numbers(line: &str) -> Vec<f64> {
    line.split(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E')))
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse().ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invert_round_trip() {
        let m = [[2.0, 0.0, 1.0, 3.0], [0.0, 1.0, 0.0, -1.0], [1.0, 0.0, 3.0, 0.5], [0.0, 0.0, 0.0, 1.0]];
        let p = mul(&m, &invert(&m).unwrap());
        for i in 0..4 {
            for j in 0..4 {
                assert!((p[i][j] - IDENTITY[i][j]).abs() < 1e-12);
            }
        }
    }

    #[test]
    fn plane_line_parses() {
        assert_eq!(parse_numbers("(0.0, 0.0, 1.0), -100.0000"), vec![0.0, 0.0, 1.0, -100.0]);
        assert_eq!(parse_numbers("(-50.8000, 38.1000, -1e2)"), vec![-50.8, 38.1, -100.0]);
    }
}
