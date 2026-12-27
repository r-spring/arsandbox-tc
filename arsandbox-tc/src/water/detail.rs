// AR Sandbox TC: procedural tileable 128x128 RGBA8 water detail texture for decoupled surface realism.
// Packing: R,G = capillary ripple normal XY; B = Voronoi underwater caustics; A = fBm shoreline/crest foam.
// Copyright (C) 2026 the AR Sandbox TC authors (GPL 2 or later).

use crate::gl::glow;
use glow::HasContext;

const SIZE: usize = 128;

fn hash2(mut x: i32, mut y: i32, period: i32, seed: u32) -> f32 {
    x = x.rem_euclid(period);
    y = y.rem_euclid(period);
    let mut h = (x as u32).wrapping_mul(374_761_393) ^ (y as u32).wrapping_mul(668_265_263) ^ seed.wrapping_mul(1_274_126_177);
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    h ^= h >> 16;
    (h & 0x00ff_ffff) as f32 * (1.0 / 16_777_215.0)
}

fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

/// Seamless periodic 2D value noise in `[0, 1]` over `[0, 1)^2` with integer frequency `period`.
fn tile_noise(u: f32, v: f32, period: i32, seed: u32) -> f32 {
    let x = u * period as f32;
    let y = v * period as f32;
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let fx = smooth(x - ix as f32);
    let fy = smooth(y - iy as f32);
    let a = hash2(ix, iy, period, seed);
    let b = hash2(ix + 1, iy, period, seed);
    let c = hash2(ix, iy + 1, period, seed);
    let d = hash2(ix + 1, iy + 1, period, seed);
    let ab = a + (b - a) * fx;
    let cd = c + (d - c) * fx;
    ab + (cd - ab) * fy
}

/// Seamless periodic cellular/Voronoi ridge intensity in `[0, 1]` for underwater caustic filaments.
fn tile_caustic(u: f32, v: f32, period: i32, seed: u32) -> f32 {
    let x = u * period as f32;
    let y = v * period as f32;
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let mut d1 = 10.0f32;
    let mut d2 = 10.0f32;
    for dy in -1..=1 {
        for dx in -1..=1 {
            let cx = ix + dx;
            let cy = iy + dy;
            let jx = hash2(cx, cy, period, seed) * 0.78 + 0.11;
            let jy = hash2(cx, cy, period, seed.wrapping_add(97)) * 0.78 + 0.11;
            let px = cx as f32 + jx - x;
            let py = cy as f32 + jy - y;
            let dist = (px * px + py * py).sqrt();
            if dist < d1 {
                d2 = d1;
                d1 = dist;
            } else if dist < d2 {
                d2 = dist;
            }
        }
    }
    // Sharp bright filament near cell edges (d2 - d1 -> 0).
    let edge = (1.0 - ((d2 - d1) * 2.4).clamp(0.0, 1.0)).powf(2.2);
    edge.clamp(0.0, 1.0)
}

/// Generates deterministic 128x128 RGBA8 pixel bytes.
pub fn generate_bytes() -> Vec<u8> {
    // 1. Periodic capillary wave height field for clean analytical-like finite-difference normals.
    let mut height = vec![0.0f32; SIZE * SIZE];
    for y in 0..SIZE {
        let v = y as f32 / SIZE as f32;
        for x in 0..SIZE {
            let u = x as f32 / SIZE as f32;
            let tau = std::f32::consts::TAU;
            // Blend organic multi-octave periodic noise with subtle directional capillary harmonics.
            let n = tile_noise(u, v, 8, 11) * 0.50
                + tile_noise(u, v, 16, 23) * 0.30
                + tile_noise(u, v, 32, 37) * 0.20;
            let w = (tau * (u * 3.0 + v * 2.0)).sin() * 0.14
                + (tau * (u * 5.0 - v * 4.0) + 1.1).sin() * 0.10
                + (tau * (-u * 2.0 + v * 6.0) + 2.3).sin() * 0.08;
            height[y * SIZE + x] = n + w;
        }
    }

    let mut rgba = vec![0u8; SIZE * SIZE * 4];
    for y in 0..SIZE {
        let ym = (y + SIZE - 1) % SIZE;
        let yp = (y + 1) % SIZE;
        let v = y as f32 / SIZE as f32;
        for x in 0..SIZE {
            let xm = (x + SIZE - 1) % SIZE;
            let xp = (x + 1) % SIZE;
            let u = x as f32 / SIZE as f32;

            let dx = (height[y * SIZE + xp] - height[y * SIZE + xm]) * 2.6;
            let dy = (height[yp * SIZE + x] - height[ym * SIZE + x]) * 2.6;
            let inv = 1.0 / (dx * dx + dy * dy + 1.0).sqrt();
            let nx = (-dx * inv * 0.5 + 0.5).clamp(0.0, 1.0);
            let ny = (-dy * inv * 0.5 + 0.5).clamp(0.0, 1.0);

            let c = (tile_caustic(u, v, 6, 101) * 0.72 + tile_caustic(u, v, 12, 211) * 0.38).clamp(0.0, 1.0);
            let foam = (tile_noise(u, v, 8, 307) * 0.55
                + tile_noise(u, v, 16, 409) * 0.30
                + tile_noise(u, v, 32, 521) * 0.15)
                .clamp(0.0, 1.0);

            let i = (y * SIZE + x) * 4;
            rgba[i] = (nx * 255.0).round() as u8;
            rgba[i + 1] = (ny * 255.0).round() as u8;
            rgba[i + 2] = (c * 255.0).round() as u8;
            rgba[i + 3] = (foam * 255.0).round() as u8;
        }
    }
    rgba
}

/// Uploads the procedural 128x128 RGBA8 water detail texture with mipmaps and REPEAT wrap.
pub fn create_texture(gl: &glow::Context) -> Result<glow::Texture, String> {
    let bytes = generate_bytes();
    unsafe {
        let t = gl.create_texture()?;
        gl.bind_texture(glow::TEXTURE_2D, Some(t));
        for (p, v) in [
            (glow::TEXTURE_MIN_FILTER, glow::LINEAR_MIPMAP_NEAREST),
            (glow::TEXTURE_MAG_FILTER, glow::LINEAR),
            (glow::TEXTURE_WRAP_S, glow::REPEAT),
            (glow::TEXTURE_WRAP_T, glow::REPEAT),
        ] {
            gl.tex_parameter_i32(glow::TEXTURE_2D, p, v as i32);
        }
        gl.tex_image_2d(
            glow::TEXTURE_2D,
            0,
            glow::RGBA8 as i32,
            SIZE as i32,
            SIZE as i32,
            0,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            glow::PixelUnpackData::Slice(Some(&bytes)),
        );
        gl.generate_mipmap(glow::TEXTURE_2D);
        gl.bind_texture(glow::TEXTURE_2D, None);
        Ok(t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detail_texture_is_deterministic_and_non_flat() {
        let a = generate_bytes();
        let b = generate_bytes();
        assert_eq!(a.len(), SIZE * SIZE * 4);
        assert_eq!(a, b);
        let (mut min_c, mut max_c) = (255u8, 0u8);
        let (mut min_f, mut max_f) = (255u8, 0u8);
        for px in a.chunks_exact(4) {
            min_c = min_c.min(px[2]);
            max_c = max_c.max(px[2]);
            min_f = min_f.min(px[3]);
            max_f = max_f.max(px[3]);
        }
        assert!(max_c - min_c > 120, "caustics too flat: {min_c}..{max_c}");
        assert!(max_f - min_f > 80, "foam too flat: {min_f}..{max_f}");
    }
}
