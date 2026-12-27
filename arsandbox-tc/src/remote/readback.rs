// AR Sandbox TC: non-blocking GPU readback of bathymetry, water surface, and snow grids for remote streaming.
// Copyright (C) 2026 the AR Sandbox TC authors. Based on RemoteServer.cpp and WaterTable2.cpp of the AR Sandbox
// (Oliver Kreylos, GPL 2 or later).
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use crate::boxlayout::BoxLayout;
use crate::geom::{self, Mat4};
use crate::gl::{self, glow, Framebuffer};
use crate::terrain::Terrain;
use crate::water::{base_transform, ortho, Water};
use glow::HasContext;

/// One 2-slot `GL_PIXEL_PACK_BUFFER` ring for non-blocking asynchronous `glReadPixels`.
struct PboRing {
    buffers: [glow::Buffer; 2],
    byte_len: usize,
    pending: [bool; 2],
    next_write: usize,
}

impl PboRing {
    fn new(gl: &glow::Context, float_count: usize) -> Result<Self, String> {
        let byte_len = float_count * std::mem::size_of::<f32>();
        let buffers = unsafe {
            let b0 = gl.create_buffer()?;
            let b1 = gl.create_buffer()?;
            for b in [b0, b1] {
                gl.bind_buffer(glow::PIXEL_PACK_BUFFER, Some(b));
                gl.buffer_data_size(glow::PIXEL_PACK_BUFFER, byte_len as i32, glow::STREAM_READ);
            }
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
            [b0, b1]
        };
        Ok(PboRing { buffers, byte_len, pending: [false; 2], next_write: 0 })
    }

    fn delete(&self, gl: &glow::Context) {
        unsafe {
            for b in self.buffers {
                gl.delete_buffer(b);
            }
        }
    }

    /// Reads the previously initiated slot (if ready) into `out`, returning `true` when new data was copied.
    fn collect_previous(&mut self, gl: &glow::Context, out: &mut Vec<f32>) -> bool {
        let slot = self.next_write;
        if !self.pending[slot] {
            return false;
        }
        let count = self.byte_len / std::mem::size_of::<f32>();
        out.resize(count, 0.0);
        unsafe {
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, Some(self.buffers[slot]));
            let bytes = std::slice::from_raw_parts_mut(out.as_mut_ptr().cast::<u8>(), self.byte_len);
            gl.get_buffer_sub_data(glow::PIXEL_PACK_BUFFER, 0, bytes);
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
        }
        self.pending[slot] = false;
        true
    }

    /// Starts an asynchronous `GL_RED`/`GL_FLOAT` readback from `fb` attachment 0 into the current slot.
    fn start_read(&mut self, gl: &glow::Context, fb: glow::Framebuffer, tex: glow::Texture, w: usize, h: usize) {
        let slot = self.next_write;
        unsafe {
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(fb));
            gl.framebuffer_texture_2d(glow::READ_FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_RECTANGLE, Some(tex), 0);
            gl.read_buffer(glow::COLOR_ATTACHMENT0);
            gl.pixel_store_i32(glow::PACK_ALIGNMENT, 1);
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, Some(self.buffers[slot]));
            gl.read_pixels(0, 0, w as i32, h as i32, glow::RED, glow::FLOAT, glow::PixelPackData::BufferOffset(0));
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, None);
        }
        self.pending[slot] = true;
        self.next_write = 1 - slot;
    }

    /// Synchronous readback into `out` (used in deterministic `--fixed-step` mode and for the initial frame).
    fn read_sync(gl: &glow::Context, fb: glow::Framebuffer, tex: glow::Texture, w: usize, h: usize, out: &mut Vec<f32>) {
        out.resize(w * h, 0.0);
        unsafe {
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(fb));
            gl.framebuffer_texture_2d(glow::READ_FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_RECTANGLE, Some(tex), 0);
            gl.read_buffer(glow::COLOR_ATTACHMENT0);
            gl.pixel_store_i32(glow::PACK_ALIGNMENT, 1);
            let bytes = std::slice::from_raw_parts_mut(out.as_mut_ptr().cast::<u8>(), w * h * 4);
            gl.read_pixels(0, 0, w as i32, h as i32, glow::RED, glow::FLOAT, glow::PixelPackData::Slice(Some(bytes)));
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, None);
        }
    }
}

/// Captured float grids ready to be handed to the remote encoder thread.
pub struct CapturedGrids {
    pub bathymetry: Vec<f32>,
    pub water_level: Vec<f32>,
    pub snow_height: Vec<f32>,
    pub has_water: bool,
    pub has_snow: bool,
}

/// Manages GPU readback of `(bathymetry, waterLevel, snowHeight)` for `RemoteServer`, including a fallback
/// offscreen elevation target so streaming also works when water simulation is disabled (`waterSpeed <= 0`).
pub struct AsyncReadback {
    grid_size: (usize, usize),
    bathy_size: (usize, usize),
    read_fb: glow::Framebuffer,
    bathy_pbo: PboRing,
    water_pbo: PboRing,
    snow_pbo: PboRing,
    /// Fallback bathymetry render target used only when `water` is `None`.
    fallback_bathy: Option<(glow::Texture, Framebuffer, Mat4, f32)>,
    /// Last collected CPU arrays (reused so unchanged grids don't need re-reading).
    last_bathy: Vec<f32>,
    last_water: Vec<f32>,
    last_snow: Vec<f32>,
    bathy_valid: bool,
    bathy_dirty: bool,
    water_ever_seen: bool,
    snow_ever_seen: bool,
    initialized: bool,
}

/// Computes the same box-space bathymetry projection matrix that `Water::new` uses.
pub fn box_geometry(layout: &BoxLayout, grid_size: (usize, usize), elevation: (f64, f64)) -> Result<([f32; 2], Mat4), String> {
    let (base, _, bpc) = base_transform(layout);
    let bb = bpc.map(|p| geom::transform_point(&base, p));
    let domain_min = [bb[0][0].max(bb[2][0]), bb[0][1].max(bb[1][1]), elevation.0];
    let domain_max = [bb[1][0].min(bb[3][0]), bb[2][1].min(bb[3][1]), elevation.1];
    if !(domain_max[0] > domain_min[0] && domain_max[1] > domain_min[1]) {
        return Err("The box corners do not enclose an area for remote streaming.".into());
    }
    let cell_size = [((domain_max[0] - domain_min[0]) / grid_size.0 as f64) as f32, ((domain_max[1] - domain_min[1]) / grid_size.1 as f64) as f32];
    let (hw, hh) = ((cell_size[0] / 2.0) as f64, (cell_size[1] / 2.0) as f64);
    let z_max = domain_max[2].max(domain_min[2] + 1.0);
    let pmv = geom::mul(&ortho(domain_min[0] + hw, domain_max[0] - hw, domain_min[1] + hh, domain_max[1] - hh, -z_max, -domain_min[2]), &base);
    Ok((cell_size, pmv))
}

impl AsyncReadback {
    pub fn new(
        gl: &glow::Context,
        grid_size: (usize, usize),
        layout: &BoxLayout,
        elevation: (f64, f64),
        with_water: bool,
    ) -> Result<Self, String> {
        let bathy_size = (grid_size.0 - 1, grid_size.1 - 1);
        let read_fb = unsafe { gl.create_framebuffer()? };
        let bathy_pbo = PboRing::new(gl, bathy_size.0 * bathy_size.1)?;
        let water_pbo = match PboRing::new(gl, grid_size.0 * grid_size.1) {
            Ok(p) => p,
            Err(e) => {
                bathy_pbo.delete(gl);
                unsafe { gl.delete_framebuffer(read_fb) };
                return Err(e);
            }
        };
        let snow_pbo = match PboRing::new(gl, grid_size.0 * grid_size.1) {
            Ok(p) => p,
            Err(e) => {
                bathy_pbo.delete(gl);
                water_pbo.delete(gl);
                unsafe { gl.delete_framebuffer(read_fb) };
                return Err(e);
            }
        };
        let fallback_bathy = if !with_water {
            let (_, pmv) = box_geometry(layout, grid_size, elevation)?;
            let floor = elevation.0 as f32;
            let init = vec![floor; bathy_size.0 * bathy_size.1];
            let tex = gl::rect_texture(gl, glow::R32F, bathy_size.0, bathy_size.1, glow::RED, glow::FLOAT, Some(gl::bytes_of(&init)))?;
            let fb = Framebuffer::new(gl, &[tex], None)?;
            Some((tex, fb, pmv, floor))
        } else {
            None
        };
        Ok(AsyncReadback {
            grid_size,
            bathy_size,
            read_fb,
            bathy_pbo,
            water_pbo,
            snow_pbo,
            fallback_bathy,
            last_bathy: vec![elevation.0 as f32; bathy_size.0 * bathy_size.1],
            last_water: vec![elevation.0 as f32; grid_size.0 * grid_size.1],
            last_snow: vec![0.0; grid_size.0 * grid_size.1],
            bathy_valid: false,
            bathy_dirty: true,
            water_ever_seen: false,
            snow_ever_seen: false,
            initialized: false,
        })
    }

    /// Marks bathymetry dirty whenever the depth image or sculpting updates.
    pub fn mark_sand_changed(&mut self) {
        self.bathy_dirty = true;
    }

    /// Captures the current grids. In live mode, collects the prior capture's PBOs (non-blocking) and kicks off
    /// the next async DMA transfer. In `sync` mode (`--fixed-step`), reads synchronously for frame-exact output.
    pub fn capture(&mut self, gl: &glow::Context, terrain: &Terrain, water: Option<&Water>, sync: bool) -> Option<CapturedGrids> {
        let (bathy_tex, water_tex, snow_tex, has_water, has_snow) = match water {
            Some(w) => {
                let (bt, qt, st) = w.textures();
                (bt, Some(qt), Some(st), w.has_water(), w.has_snow())
            }
            None => {
                let (bt, fb, pmv, floor) = self.fallback_bathy.as_ref()?;
                if self.bathy_dirty || !self.bathy_valid {
                    unsafe {
                        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fb.id));
                        gl.draw_buffers(&[glow::COLOR_ATTACHMENT0]);
                        gl.viewport(0, 0, self.bathy_size.0 as i32, self.bathy_size.1 as i32);
                        gl.clear_buffer_f32_slice(glow::COLOR, 0, &[*floor, 0.0, 0.0, 1.0]);
                    }
                    terrain.draw_elevation(gl, pmv);
                    unsafe { gl.bind_framebuffer(glow::FRAMEBUFFER, None) };
                }
                (*bt, None, None, false, false)
            }
        };

        let (bw, bh) = self.bathy_size;
        let (gw, gh) = self.grid_size;

        if sync || !self.initialized {
            if self.bathy_dirty || !self.bathy_valid {
                PboRing::read_sync(gl, self.read_fb, bathy_tex, bw, bh, &mut self.last_bathy);
                self.bathy_valid = true;
                self.bathy_dirty = false;
            }
            if has_water {
                if let Some(wt) = water_tex {
                    PboRing::read_sync(gl, self.read_fb, wt, gw, gh, &mut self.last_water);
                    self.water_ever_seen = true;
                }
            }
            if has_snow {
                if let Some(st) = snow_tex {
                    PboRing::read_sync(gl, self.read_fb, st, gw, gh, &mut self.last_snow);
                    self.snow_ever_seen = true;
                }
            }
            self.initialized = true;
            return Some(CapturedGrids {
                bathymetry: self.last_bathy.clone(),
                water_level: self.last_water.clone(),
                snow_height: self.last_snow.clone(),
                has_water: has_water && self.water_ever_seen,
                has_snow: has_snow && self.snow_ever_seen,
            });
        }

        // Async double-buffered path: collect previous transfers before issuing the new ones.
        let got_bathy = self.bathy_pbo.collect_previous(gl, &mut self.last_bathy);
        if got_bathy {
            self.bathy_valid = true;
        }
        let got_water = self.water_pbo.collect_previous(gl, &mut self.last_water);
        if got_water {
            self.water_ever_seen = true;
        }
        let got_snow = self.snow_pbo.collect_previous(gl, &mut self.last_snow);
        if got_snow {
            self.snow_ever_seen = true;
        }

        if self.bathy_dirty || !self.bathy_valid {
            self.bathy_pbo.start_read(gl, self.read_fb, bathy_tex, bw, bh);
            self.bathy_dirty = false;
        }
        if has_water {
            if let Some(wt) = water_tex {
                self.water_pbo.start_read(gl, self.read_fb, wt, gw, gh);
            }
        }
        if has_snow {
            if let Some(st) = snow_tex {
                self.snow_pbo.start_read(gl, self.read_fb, st, gw, gh);
            }
        }

        if !self.bathy_valid {
            return None;
        }
        Some(CapturedGrids {
            bathymetry: self.last_bathy.clone(),
            water_level: self.last_water.clone(),
            snow_height: self.last_snow.clone(),
            has_water: has_water && self.water_ever_seen,
            has_snow: has_snow && self.snow_ever_seen,
        })
    }

    pub fn delete(&self, gl: &glow::Context) {
        self.bathy_pbo.delete(gl);
        self.water_pbo.delete(gl);
        self.snow_pbo.delete(gl);
        if let Some((tex, fb, _, _)) = &self.fallback_bathy {
            fb.delete(gl);
            unsafe { gl.delete_texture(*tex) };
        }
        unsafe { gl.delete_framebuffer(self.read_fb) };
    }
}
