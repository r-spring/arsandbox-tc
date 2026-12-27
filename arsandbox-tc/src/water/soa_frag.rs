// AR Sandbox TC: Tier 1 OpenGL 3.3 Core Structure-of-Arrays (R32F surface + RG32F momentum)
// Kurganov-Petrova RK2 fragment solver with async PBO CFL readback, dead-snow skip, and once-per-frame rain disc.
// Copyright (C) 2026 the AR Sandbox TC authors (GPL 2 or later).

use super::{
    bind_unit, loc, set_f32, set_ivec2, set_sampler_unit, set_vec2, target1, target2, target3, Adders, MaxStepLocs, RkLocs, SharedParams,
    StepLocs, REDUCE_CPU_THRESHOLD, REDUCE_TILE,
};
use crate::gl::{self, glow, Framebuffer, Program};
use glow::HasContext;
use std::path::Path;

/// 2-slot async PBO ring for reading the tiny (<= 16x16) R32F CFL tile without blocking the CPU/GPU pipeline.
struct CflPboRing {
    pbos: [glow::Buffer; 2],
    fences: [Option<glow::Fence>; 2],
    counts: [usize; 2],
    write: usize,
    byte_cap: usize,
}

impl CflPboRing {
    fn new(gl: &glow::Context, max_floats: usize) -> Result<Self, String> {
        let byte_cap = max_floats * 4;
        let pbos = unsafe {
            let b0 = gl.create_buffer()?;
            let b1 = match gl.create_buffer() {
                Ok(b) => b,
                Err(e) => {
                    gl.delete_buffer(b0);
                    return Err(e);
                }
            };
            for b in [b0, b1] {
                gl.bind_buffer(glow::PIXEL_PACK_BUFFER, Some(b));
                gl.buffer_data_size(glow::PIXEL_PACK_BUFFER, byte_cap as i32, glow::STREAM_READ);
            }
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
            [b0, b1]
        };
        Ok(CflPboRing { pbos, fences: [None, None], counts: [0, 0], write: 0, byte_cap })
    }

    /// Non-blocking poll of any finished PBO transfer; returns minimum float if new data arrived.
    fn poll_min(&mut self, gl: &glow::Context, buf: &mut [f32]) -> Option<f32> {
        let mut latest = None;
        for slot in [self.write, 1 - self.write] {
            let Some(fence) = self.fences[slot] else { continue };
            let status = unsafe { gl.client_wait_sync(fence, 0, 0) };
            if status == glow::ALREADY_SIGNALED || status == glow::CONDITION_SATISFIED {
                let count = self.counts[slot].min(buf.len());
                unsafe {
                    gl.delete_sync(fence);
                    gl.bind_buffer(glow::PIXEL_PACK_BUFFER, Some(self.pbos[slot]));
                    let bytes = std::slice::from_raw_parts_mut(buf.as_mut_ptr().cast::<u8>(), count * 4);
                    gl.get_buffer_sub_data(glow::PIXEL_PACK_BUFFER, 0, bytes);
                    gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
                }
                self.fences[slot] = None;
                let mut best = 1.0e30f32;
                for &v in &buf[..count] {
                    if v < best {
                        best = v;
                    }
                }
                latest = Some(best);
            }
        }
        latest
    }

    /// Starts an asynchronous `GL_RED`/`GL_FLOAT` readback of the currently bound framebuffer attachment 0.
    fn start_read(&mut self, gl: &glow::Context, w: usize, h: usize) {
        let count = w * h;
        debug_assert!(count * 4 <= self.byte_cap);
        let slot = self.write;
        if let Some(old) = self.fences[slot].take() {
            unsafe { gl.delete_sync(old) };
        }
        unsafe {
            gl.read_buffer(glow::COLOR_ATTACHMENT0);
            gl.pixel_store_i32(glow::PACK_ALIGNMENT, 1);
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, Some(self.pbos[slot]));
            gl.read_pixels(0, 0, w as i32, h as i32, glow::RED, glow::FLOAT, glow::PixelPackData::BufferOffset(0));
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
            self.fences[slot] = gl.fence_sync(glow::SYNC_GPU_COMMANDS_COMPLETE, 0).ok();
        }
        self.counts[slot] = count;
        self.write = 1 - slot;
    }

    fn delete(&mut self, gl: &glow::Context) {
        unsafe {
            for f in self.fences.iter_mut().filter_map(Option::take) {
                gl.delete_sync(f);
            }
            for b in self.pbos {
                gl.delete_buffer(b);
            }
        }
    }
}

struct SoaPrograms {
    bathy_update: Program,
    init_dry: Program,
    deriv_measure: Program,
    euler: Program,
    euler_locs: StepLocs,
    deriv_euler: Program,
    deriv_euler_locs: StepLocs,
    max_step: Program,
    max_step_locs: MaxStepLocs,
    rk_pure: Program,
    rk_pure_locs: RkLocs,
    rk_const: Program,
    rk_const_locs: RkLocs,
    rk_water: Program,
    rk_water_locs: RkLocs,
    rk_const_snow: Program,
    rk_const_snow_locs: RkLocs,
    rk_water_snow: Program,
    rk_water_snow_locs: RkLocs,
}

impl SoaPrograms {
    fn delete(&self, gl: &glow::Context) {
        self.bathy_update.delete(gl);
        self.init_dry.delete(gl);
        self.deriv_measure.delete(gl);
        self.euler.delete(gl);
        self.deriv_euler.delete(gl);
        self.max_step.delete(gl);
        self.rk_pure.delete(gl);
        self.rk_const.delete(gl);
        self.rk_water.delete(gl);
        self.rk_const_snow.delete(gl);
        self.rk_water_snow.delete(gl);
    }
}

pub(super) struct SoaFragBackend {
    size: (usize, usize),
    cell_min: f32,
    surface: [glow::Texture; 3],
    momentum: [glow::Texture; 3],
    cur_s: usize,
    cur_m: usize,
    deriv_w: glow::Texture,
    deriv_m: glow::Texture,
    cfl_grid: glow::Texture,
    max_step: [glow::Texture; 2],
    deriv_fb: Framebuffer,
    max_step_fb: [Framebuffer; 2],
    /// Integration FBO attachments: 0..2 surface[0..2], 3..5 momentum[0..2], 6..7 snow[0..1].
    integration_fb: Framebuffer,
    programs: SoaPrograms,
    cfl_read_buf: Vec<f32>,
    cfl_pbo: CflPboRing,
    cached_cfl: Option<f32>,
}

impl SoaFragBackend {
    pub fn new(gl: &glow::Context, shaders: &Path, pass_vs: &str, p: &SharedParams, snow: [glow::Texture; 2]) -> Result<Self, String> {
        let (w, h) = p.size;
        let r0 = (w.div_ceil(REDUCE_TILE).max(1), h.div_ceil(REDUCE_TILE).max(1));
        let r1 = (r0.0.div_ceil(REDUCE_TILE).max(1), r0.1.div_ceil(REDUCE_TILE).max(1));
        let tex = |internal: u32, tw: usize, th: usize, format: u32, fill: &[f32]| {
            let data: Vec<f32> = fill.iter().copied().cycle().take(tw * th * fill.len()).collect();
            gl::rect_texture(gl, internal, tw, th, format, glow::FLOAT, Some(gl::bytes_of(&data)))
        };
        let surface = [
            tex(glow::R32F, w, h, glow::RED, &[p.floor])?,
            tex(glow::R32F, w, h, glow::RED, &[p.floor])?,
            tex(glow::R32F, w, h, glow::RED, &[p.floor])?,
        ];
        let momentum = [
            tex(glow::RG32F, w, h, glow::RG, &[0.0, 0.0])?,
            tex(glow::RG32F, w, h, glow::RG, &[0.0, 0.0])?,
            tex(glow::RG32F, w, h, glow::RG, &[0.0, 0.0])?,
        ];
        let deriv_w = tex(glow::R32F, w, h, glow::RED, &[0.0])?;
        let deriv_m = tex(glow::RG32F, w, h, glow::RG, &[0.0, 0.0])?;
        let cfl_grid = tex(glow::R32F, w, h, glow::RED, &[10000.0])?;
        let max_step = [
            tex(glow::R32F, r0.0, r0.1, glow::RED, &[10000.0])?,
            tex(glow::R32F, r1.0, r1.1, glow::RED, &[10000.0])?,
        ];

        let deriv_fb = Framebuffer::new(gl, &[deriv_w, deriv_m, cfl_grid], None)?;
        let max_step_fb = [Framebuffer::new(gl, &[max_step[0]], None)?, Framebuffer::new(gl, &[max_step[1]], None)?];
        let integration_fb = Framebuffer::new(
            gl,
            &[surface[0], surface[1], surface[2], momentum[0], momentum[1], momentum[2], snow[0], snow[1]],
            None,
        )?;

        let src = gl::shader_source(shaders, "Water2SoaStep.fs")?;
        let edge_mode = p.edges.shader_mode();
        let build = |step_mode: u32, fused: u32, has_snow: u32, use_water: u32| -> Result<Program, String> {
            let defs = format!(
                "#define STEP_MODE {step_mode}\n#define EDGE_MODE {edge_mode}\n#define FUSED_UPDATE {fused}\n#define HAS_SNOW {has_snow}\n#define USE_WATER_TEX {use_water}\n"
            );
            let prog = Program::new(gl, "Water2SoaStep", &[gl::GLSL_VERSION, pass_vs], &[gl::GLSL_VERSION, &defs, &src])?;
            prog.bind(gl);
            set_ivec2(gl, &prog, "bMax", p.b_max);
            set_ivec2(gl, &prog, "qMax", p.q_max);
            match step_mode {
                4 => {
                    set_sampler_unit(gl, &prog, "oldBathymetrySampler", 0);
                    set_sampler_unit(gl, &prog, "newBathymetrySampler", 1);
                    set_sampler_unit(gl, &prog, "surfaceSampler", 2);
                }
                5 => {
                    set_sampler_unit(gl, &prog, "bathymetrySampler", 0);
                }
                3 => {
                    set_sampler_unit(gl, &prog, "surfaceSampler", 0);
                    set_sampler_unit(gl, &prog, "momentumSampler", 1);
                    set_sampler_unit(gl, &prog, "derivWSampler", 2);
                    set_sampler_unit(gl, &prog, "derivMSampler", 3);
                }
                _ => {
                    set_vec2(gl, &prog, "halfCellSize", [p.cell_size[0] * 0.5, p.cell_size[1] * 0.5]);
                    set_vec2(gl, &prog, "invCellSize", [1.0 / p.cell_size[0], 1.0 / p.cell_size[1]]);
                    set_f32(gl, &prog, "halfTheta", p.theta * 0.5);
                    set_f32(gl, &prog, "g", p.g);
                    set_f32(gl, &prog, "halfG", p.g * 0.5);
                    set_f32(gl, &prog, "epsilon", p.epsilon);
                    set_f32(gl, &prog, "hDesing", p.h_desing);
                    set_vec2(gl, &prog, "maxPropagationSpeed", p.max_propagation_speed);
                    set_sampler_unit(gl, &prog, "bathymetrySampler", 0);
                    set_sampler_unit(gl, &prog, "surfaceSampler", 1);
                    set_sampler_unit(gl, &prog, "momentumSampler", 2);
                    if step_mode == 2 {
                        set_sampler_unit(gl, &prog, "surfaceOrigSampler", 3);
                        set_sampler_unit(gl, &prog, "momentumOrigSampler", 4);
                        if fused != 0 {
                            if has_snow != 0 {
                                set_sampler_unit(gl, &prog, "snowSampler", 5);
                            }
                            if use_water != 0 {
                                set_sampler_unit(gl, &prog, "waterSampler", 6);
                            }
                        }
                    }
                }
            }
            Ok(prog)
        };
        let rk_locs_of = |prog: &Program| RkLocs {
            step_size: loc(gl, prog, "stepSize"),
            attenuation: loc(gl, prog, "attenuation"),
            snow_line: loc(gl, prog, "snowLine"),
            snow_melt: loc(gl, prog, "snowMelt"),
            constant_precip: loc(gl, prog, "constantPrecip"),
        };

        let bathy_update = build(4, 0, 0, 0)?;
        let init_dry = build(5, 0, 0, 0)?;
        let deriv_measure = build(0, 0, 0, 0)?;
        let euler = build(3, 0, 0, 0)?;
        let euler_locs = StepLocs { step_size: loc(gl, &euler, "stepSize"), attenuation: loc(gl, &euler, "attenuation") };
        let deriv_euler = build(1, 0, 0, 0)?;
        let deriv_euler_locs = StepLocs { step_size: loc(gl, &deriv_euler, "stepSize"), attenuation: loc(gl, &deriv_euler, "attenuation") };
        let rk_pure = build(2, 0, 0, 0)?;
        let rk_pure_locs = rk_locs_of(&rk_pure);
        let rk_const = build(2, 1, 0, 0)?;
        let rk_const_locs = rk_locs_of(&rk_const);
        let rk_water = build(2, 1, 0, 1)?;
        let rk_water_locs = rk_locs_of(&rk_water);
        let rk_const_snow = build(2, 1, 1, 0)?;
        let rk_const_snow_locs = rk_locs_of(&rk_const_snow);
        let rk_water_snow = build(2, 1, 1, 1)?;
        let rk_water_snow_locs = rk_locs_of(&rk_water_snow);

        let max_fs = gl::shader_source(shaders, "Water2MaxStepSizeShader.fs")?;
        let max_step_prog = Program::new(gl, "Water2MaxStepSizeShader", &[gl::GLSL_VERSION, pass_vs], &[gl::GLSL_VERSION, "#define FROM_DERIVATIVE 0\n", &max_fs])?;
        max_step_prog.bind(gl);
        set_sampler_unit(gl, &max_step_prog, "maxStepSizeSampler", 0);
        let max_step_locs = MaxStepLocs { max_coord: loc(gl, &max_step_prog, "maxCoord") };

        let programs = SoaPrograms {
            bathy_update,
            init_dry,
            deriv_measure,
            euler,
            euler_locs,
            deriv_euler,
            deriv_euler_locs,
            max_step: max_step_prog,
            max_step_locs,
            rk_pure,
            rk_pure_locs,
            rk_const,
            rk_const_locs,
            rk_water,
            rk_water_locs,
            rk_const_snow,
            rk_const_snow_locs,
            rk_water_snow,
            rk_water_snow_locs,
        };
        let cfl_pbo = CflPboRing::new(gl, REDUCE_CPU_THRESHOLD * REDUCE_CPU_THRESHOLD)?;
        Ok(SoaFragBackend {
            size: p.size,
            cell_min: p.cell_size[0].min(p.cell_size[1]),
            surface,
            momentum,
            cur_s: 0,
            cur_m: 0,
            deriv_w,
            deriv_m,
            cfl_grid,
            max_step,
            deriv_fb,
            max_step_fb,
            integration_fb,
            programs,
            cfl_read_buf: vec![0.0; REDUCE_CPU_THRESHOLD * REDUCE_CPU_THRESHOLD],
            cfl_pbo,
            cached_cfl: None,
        })
    }

    pub fn current_surface(&self) -> glow::Texture {
        self.surface[self.cur_s]
    }

    pub fn current_momentum(&self) -> glow::Texture {
        self.momentum[self.cur_m]
    }

    pub fn init_dry(&mut self, gl: &glow::Context, bathy: glow::Texture, quad_vao: glow::VertexArray) {
        self.programs.init_dry.bind(gl);
        bind_unit(gl, 0, bathy);
        unsafe { gl.bind_vertex_array(Some(quad_vao)) };
        for i in 0..3u32 {
            target2(gl, &self.integration_fb, i, 3 + i, Some(self.size));
            unsafe { gl.draw_arrays(glow::TRIANGLE_FAN, 0, 4) };
        }
        unsafe {
            gl.bind_vertex_array(None);
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        }
        self.cur_s = 0;
        self.cur_m = 0;
        self.cached_cfl = None;
    }

    pub fn update_bathymetry(&mut self, gl: &glow::Context, old_b: glow::Texture, new_b: glow::Texture, quad_vao: glow::VertexArray) {
        let new_s = 1 - self.cur_s;
        target1(gl, &self.integration_fb, new_s as u32, Some(self.size));
        self.programs.bathy_update.bind(gl);
        bind_unit(gl, 0, old_b);
        bind_unit(gl, 1, new_b);
        bind_unit(gl, 2, self.surface[self.cur_s]);
        unsafe {
            gl.bind_vertex_array(Some(quad_vao));
            gl.draw_arrays(glow::TRIANGLE_FAN, 0, 4);
            gl.bind_vertex_array(None);
        }
        self.cur_s = new_s;
        // Tighten cached CFL conservatively on terrain impulse for async mode.
        if let Some(c) = self.cached_cfl.as_mut() {
            *c = c.min(self.cell_min / 22.0);
        }
    }

    /// Runs `deriv_measure` and 8x8 R32F reduction down to <= 16x16. Leaves the reduced FBO bound; returns `(rw, rh)`.
    fn measure_and_reduce(&mut self, gl: &glow::Context, bathy: glow::Texture) -> (usize, usize) {
        target3(gl, &self.deriv_fb, 0, 1, 2, Some(self.size));
        self.programs.deriv_measure.bind(gl);
        bind_unit(gl, 0, bathy);
        bind_unit(gl, 1, self.surface[self.cur_s]);
        bind_unit(gl, 2, self.momentum[self.cur_m]);
        unsafe { gl.draw_arrays(glow::TRIANGLE_FAN, 0, 4) };

        let mut reduced = self.size;
        let mut first = true;
        let mut current = 0usize;
        self.programs.max_step.bind(gl);
        while first || reduced.0 > REDUCE_CPU_THRESHOLD || reduced.1 > REDUCE_CPU_THRESHOLD {
            let next = (reduced.0.div_ceil(REDUCE_TILE), reduced.1.div_ceil(REDUCE_TILE));
            let dst = if first { 0 } else { 1 - current };
            unsafe {
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.max_step_fb[dst].id));
                gl.viewport(0, 0, next.0 as i32, next.1 as i32);
                gl.uniform_2_i32(self.programs.max_step_locs.max_coord.as_ref(), (reduced.0 - 1) as i32, (reduced.1 - 1) as i32);
            }
            let src = if first { self.cfl_grid } else { self.max_step[current] };
            bind_unit(gl, 0, src);
            unsafe { gl.draw_arrays(glow::TRIANGLE_FAN, 0, 4) };
            reduced = next;
            current = dst;
            first = false;
        }
        reduced
    }

    fn read_reduced_sync(&mut self, gl: &glow::Context, reduced: (usize, usize), max_cap: f32) -> f32 {
        let count = reduced.0 * reduced.1;
        let slice = &mut self.cfl_read_buf[..count];
        unsafe {
            let bytes = std::slice::from_raw_parts_mut(slice.as_mut_ptr().cast::<u8>(), count * 4);
            gl.read_buffer(glow::COLOR_ATTACHMENT0);
            gl.read_pixels(0, 0, reduced.0 as i32, reduced.1 as i32, glow::RED, glow::FLOAT, glow::PixelPackData::Slice(Some(bytes)));
        }
        let mut best = max_cap;
        for &v in slice.iter() {
            if v < best {
                best = v;
            }
        }
        best
    }

    #[allow(clippy::too_many_arguments)]
    pub fn run_frame(
        &mut self,
        gl: &glow::Context,
        bathy: glow::Texture,
        snow: [glow::Texture; 2],
        current_snow: &mut usize,
        water_tex: glow::Texture,
        water_fb: &Framebuffer,
        quad_vao: glow::VertexArray,
        mut total: f32,
        max_steps: u32,
        amortize_cfl: bool,
        sync_cfl: bool,
        has_snow: bool,
        water_deposit: f32,
        snow_line: f32,
        snow_melt: f32,
        adders: &Adders,
        culling: bool,
        mut atten_fn: impl FnMut(f32) -> f32,
        mut draw_adders: impl FnMut(&glow::Context, f32, &Adders, bool),
    ) -> u32 {
        // Draw local rain disc ONCE per frame as cm/s rate (multiplied by stepSize in shader).
        let has_rain_disc = adders.rain.is_some();
        if has_rain_disc {
            target1(gl, water_fb, 0, Some(self.size));
            unsafe { gl.clear_buffer_f32_slice(glow::COLOR, 0, &[water_deposit, 0.0, 0.0, 0.0]) };
            draw_adders(gl, 1.0, adders, culling);
        }
        let precip_rate = water_deposit + adders.global;

        // Harvest any ready async PBO CFL result from a previous frame (non-blocking).
        if !sync_cfl {
            if let Some(v) = self.cfl_pbo.poll_min(gl, &mut self.cfl_read_buf) {
                if v.is_finite() && v > 0.0 && v < 1.0e10 {
                    self.cached_cfl = Some(v);
                }
            }
        }

        let mut steps = 0u32;
        let mut safe = 0.0f32;
        unsafe { gl.bind_vertex_array(Some(quad_vao)) };

        while steps < max_steps && total > 1.0e-8 {
            let cs = self.cur_s;
            let cm = self.cur_m;
            let use_async_step0 = !sync_cfl && amortize_cfl && steps == 0 && self.cached_cfl.is_some();
            let measure_this = !amortize_cfl || steps == 0;

            let step = if measure_this && !use_async_step0 {
                let reduced = self.measure_and_reduce(gl, bathy);
                let s = self.read_reduced_sync(gl, reduced, total);
                if s < 1.0e10 {
                    self.cached_cfl = Some(s);
                }
                let atten = atten_fn(s);
                target2(gl, &self.integration_fb, 2, 5, Some(self.size));
                self.programs.euler.bind(gl);
                unsafe {
                    gl.uniform_1_f32(self.programs.euler_locs.step_size.as_ref(), s);
                    gl.uniform_1_f32(self.programs.euler_locs.attenuation.as_ref(), atten);
                }
                bind_unit(gl, 0, self.surface[cs]);
                bind_unit(gl, 1, self.momentum[cm]);
                bind_unit(gl, 2, self.deriv_w);
                bind_unit(gl, 3, self.deriv_m);
                unsafe { gl.draw_arrays(glow::TRIANGLE_FAN, 0, 4) };
                safe = s * 0.8;
                s
            } else if use_async_step0 {
                // Zero-stall async CFL: measure this frame's CFL into PBO for next frame, step now using 0.75 * cached_cfl!
                let reduced = self.measure_and_reduce(gl, bathy);
                self.cfl_pbo.start_read(gl, reduced.0, reduced.1);
                let cfl = self.cached_cfl.unwrap().min(total);
                let s = (cfl * 0.75).min(total).max(1.0e-6f32.min(total));
                safe = s;
                let atten = atten_fn(s);
                target2(gl, &self.integration_fb, 2, 5, Some(self.size));
                self.programs.euler.bind(gl);
                unsafe {
                    gl.uniform_1_f32(self.programs.euler_locs.step_size.as_ref(), s);
                    gl.uniform_1_f32(self.programs.euler_locs.attenuation.as_ref(), atten);
                }
                bind_unit(gl, 0, self.surface[cs]);
                bind_unit(gl, 1, self.momentum[cm]);
                bind_unit(gl, 2, self.deriv_w);
                bind_unit(gl, 3, self.deriv_m);
                unsafe { gl.draw_arrays(glow::TRIANGLE_FAN, 0, 4) };
                s
            } else {
                let s = safe.min(total);
                let atten = atten_fn(s);
                target2(gl, &self.integration_fb, 2, 5, Some(self.size));
                self.programs.deriv_euler.bind(gl);
                unsafe {
                    gl.uniform_1_f32(self.programs.deriv_euler_locs.step_size.as_ref(), s);
                    gl.uniform_1_f32(self.programs.deriv_euler_locs.attenuation.as_ref(), atten);
                }
                bind_unit(gl, 0, bathy);
                bind_unit(gl, 1, self.surface[cs]);
                bind_unit(gl, 2, self.momentum[cm]);
                unsafe { gl.draw_arrays(glow::TRIANGLE_FAN, 0, 4) };
                s
            };
            let atten = atten_fn(step);

            let constant_precip = precip_rate * step;
            let need_update = has_rain_disc || has_snow || constant_precip != 0.0;
            let dst_s = 1 - cs;
            let dst_m = 1 - cm;
            if !need_update {
                target2(gl, &self.integration_fb, dst_s as u32, 3 + dst_m as u32, None);
                self.programs.rk_pure.bind(gl);
                unsafe {
                    gl.uniform_1_f32(self.programs.rk_pure_locs.step_size.as_ref(), step);
                    gl.uniform_1_f32(self.programs.rk_pure_locs.attenuation.as_ref(), atten);
                }
                bind_unit(gl, 0, bathy);
                bind_unit(gl, 1, self.surface[2]);
                bind_unit(gl, 2, self.momentum[2]);
                bind_unit(gl, 3, self.surface[cs]);
                bind_unit(gl, 4, self.momentum[cm]);
                unsafe { gl.draw_arrays(glow::TRIANGLE_FAN, 0, 4) };
            } else if !has_snow {
                let (prog, locs) = if has_rain_disc {
                    (&self.programs.rk_water, &self.programs.rk_water_locs)
                } else {
                    (&self.programs.rk_const, &self.programs.rk_const_locs)
                };
                target2(gl, &self.integration_fb, dst_s as u32, 3 + dst_m as u32, None);
                prog.bind(gl);
                unsafe {
                    gl.uniform_1_f32(locs.step_size.as_ref(), step);
                    gl.uniform_1_f32(locs.attenuation.as_ref(), atten);
                    if !has_rain_disc {
                        gl.uniform_1_f32(locs.constant_precip.as_ref(), constant_precip);
                    }
                }
                bind_unit(gl, 0, bathy);
                bind_unit(gl, 1, self.surface[2]);
                bind_unit(gl, 2, self.momentum[2]);
                bind_unit(gl, 3, self.surface[cs]);
                bind_unit(gl, 4, self.momentum[cm]);
                if has_rain_disc {
                    bind_unit(gl, 6, water_tex);
                }
                unsafe { gl.draw_arrays(glow::TRIANGLE_FAN, 0, 4) };
            } else {
                let s = *current_snow;
                let (prog, locs) = if has_rain_disc {
                    (&self.programs.rk_water_snow, &self.programs.rk_water_snow_locs)
                } else {
                    (&self.programs.rk_const_snow, &self.programs.rk_const_snow_locs)
                };
                target3(gl, &self.integration_fb, dst_s as u32, 3 + dst_m as u32, 6 + 1 - s as u32, None);
                prog.bind(gl);
                unsafe {
                    gl.uniform_1_f32(locs.step_size.as_ref(), step);
                    gl.uniform_1_f32(locs.attenuation.as_ref(), atten);
                    gl.uniform_1_f32(locs.snow_line.as_ref(), snow_line);
                    gl.uniform_1_f32(locs.snow_melt.as_ref(), snow_melt * step);
                    if !has_rain_disc {
                        gl.uniform_1_f32(locs.constant_precip.as_ref(), constant_precip);
                    }
                }
                bind_unit(gl, 0, bathy);
                bind_unit(gl, 1, self.surface[2]);
                bind_unit(gl, 2, self.momentum[2]);
                bind_unit(gl, 3, self.surface[cs]);
                bind_unit(gl, 4, self.momentum[cm]);
                bind_unit(gl, 5, snow[s]);
                if has_rain_disc {
                    bind_unit(gl, 6, water_tex);
                }
                unsafe { gl.draw_arrays(glow::TRIANGLE_FAN, 0, 4) };
                *current_snow = 1 - s;
            }
            self.cur_s = dst_s;
            self.cur_m = dst_m;
            total -= step;
            steps += 1;
        }
        unsafe { gl.bind_vertex_array(None) };
        steps
    }

    pub fn delete(&mut self, gl: &glow::Context) {
        self.cfl_pbo.delete(gl);
        self.programs.delete(gl);
        self.deriv_fb.delete(gl);
        self.max_step_fb[0].delete(gl);
        self.max_step_fb[1].delete(gl);
        self.integration_fb.delete(gl);
        unsafe {
            for t in self.surface.into_iter().chain(self.momentum).chain(self.max_step).chain([self.deriv_w, self.deriv_m, self.cfl_grid]) {
                gl.delete_texture(t);
            }
        }
    }
}
