// AR Sandbox TC: Tier 4 Eco water solver — Bates et al. (2010) / de Almeida et al. (2012)
// Local Inertial staggered-flux shallow water (OpenGL 3.3 Core).
// Ultra-low GPU cost for older Intel/integrated GPUs while preserving exact mass conservation and lake-at-rest.
// Copyright (C) 2026 the AR Sandbox TC authors (GPL 2 or later).

use super::{
    bind_unit, loc, set_f32, set_ivec2, set_sampler_unit, set_vec2, target1, target2, Adders, SharedParams, REDUCE_CPU_THRESHOLD, REDUCE_TILE,
};
use crate::gl::{self, glow, Framebuffer, Program};
use glow::HasContext;
use std::path::Path;

struct FluxLocs {
    step_size: Option<glow::UniformLocation>,
    attenuation: Option<glow::UniformLocation>,
}

struct DepthLocs {
    step_size: Option<glow::UniformLocation>,
    snow_line: Option<glow::UniformLocation>,
    snow_melt: Option<glow::UniformLocation>,
    constant_precip: Option<glow::UniformLocation>,
}

struct MaxDepthLocs {
    max_coord: Option<glow::UniformLocation>,
    from_surface: Option<glow::UniformLocation>,
}

struct EcoPrograms {
    bathy_update: Program,
    init_dry: Program,
    flux: Program,
    flux_locs: FluxLocs,
    depth_pure: Program,
    depth_pure_locs: DepthLocs,
    depth_const: Program,
    depth_const_locs: DepthLocs,
    depth_water: Program,
    depth_water_locs: DepthLocs,
    depth_const_snow: Program,
    depth_const_snow_locs: DepthLocs,
    depth_water_snow: Program,
    depth_water_snow_locs: DepthLocs,
    max_depth: Program,
    max_depth_locs: MaxDepthLocs,
}

impl EcoPrograms {
    fn delete(&self, gl: &glow::Context) {
        self.bathy_update.delete(gl);
        self.init_dry.delete(gl);
        self.flux.delete(gl);
        self.depth_pure.delete(gl);
        self.depth_const.delete(gl);
        self.depth_water.delete(gl);
        self.depth_const_snow.delete(gl);
        self.depth_water_snow.delete(gl);
        self.max_depth.delete(gl);
    }
}

pub(super) struct EcoBackend {
    size: (usize, usize),
    cell_min: f32,
    g: f32,
    surface: [glow::Texture; 2],
    momentum: [glow::Texture; 2],
    cur_s: usize,
    cur_m: usize,
    max_h: [glow::Texture; 2],
    max_h_fb: [Framebuffer; 2],
    /// Attachments: 0..1 surface[0..1], 2..3 momentum[0..1], 4..5 snow[0..1].
    integration_fb: Framebuffer,
    programs: EcoPrograms,
    read_buf: Vec<f32>,
    pbo: [glow::Buffer; 2],
    fences: [Option<glow::Fence>; 2],
    pbo_counts: [usize; 2],
    pbo_write: usize,
    cached_max_h: Option<f32>,
    pub last_max_h: f32,
}

impl EcoBackend {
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
        ];
        let momentum = [
            tex(glow::RG32F, w, h, glow::RG, &[0.0, 0.0])?,
            tex(glow::RG32F, w, h, glow::RG, &[0.0, 0.0])?,
        ];
        let max_h = [
            tex(glow::R32F, r0.0, r0.1, glow::RED, &[0.0])?,
            tex(glow::R32F, r1.0, r1.1, glow::RED, &[0.0])?,
        ];
        let max_h_fb = [Framebuffer::new(gl, &[max_h[0]], None)?, Framebuffer::new(gl, &[max_h[1]], None)?];
        let integration_fb = Framebuffer::new(gl, &[surface[0], surface[1], momentum[0], momentum[1], snow[0], snow[1]], None)?;

        let soa_src = gl::shader_source(shaders, "Water2SoaStep.fs")?;
        let bathy_update = Program::new(gl, "Water2EcoBathy", &[gl::GLSL_VERSION, pass_vs], &[gl::GLSL_VERSION, "#define STEP_MODE 4\n", &soa_src])?;
        bathy_update.bind(gl);
        set_ivec2(gl, &bathy_update, "bMax", p.b_max);
        set_ivec2(gl, &bathy_update, "qMax", p.q_max);
        set_sampler_unit(gl, &bathy_update, "oldBathymetrySampler", 0);
        set_sampler_unit(gl, &bathy_update, "newBathymetrySampler", 1);
        set_sampler_unit(gl, &bathy_update, "surfaceSampler", 2);

        let init_dry = Program::new(gl, "Water2EcoInitDry", &[gl::GLSL_VERSION, pass_vs], &[gl::GLSL_VERSION, "#define STEP_MODE 5\n", &soa_src])?;
        init_dry.bind(gl);
        set_ivec2(gl, &init_dry, "bMax", p.b_max);
        set_ivec2(gl, &init_dry, "qMax", p.q_max);
        set_sampler_unit(gl, &init_dry, "bathymetrySampler", 0);

        let eco_src = gl::shader_source(shaders, "Water2Eco.fs")?;
        let edge_mode = if p.edges.shader_mode() == 2 { 2 } else { 1 };
        let build = |pass_mode: u32, fused: u32, has_snow: u32, use_water: u32| -> Result<Program, String> {
            let defs = format!(
                "#define PASS_MODE {pass_mode}\n#define EDGE_MODE {edge_mode}\n#define FUSED_UPDATE {fused}\n#define HAS_SNOW {has_snow}\n#define USE_WATER_TEX {use_water}\n"
            );
            let prog = Program::new(gl, "Water2Eco", &[gl::GLSL_VERSION, pass_vs], &[gl::GLSL_VERSION, &defs, &eco_src])?;
            prog.bind(gl);
            set_ivec2(gl, &prog, "bMax", p.b_max);
            set_ivec2(gl, &prog, "qMax", p.q_max);
            match pass_mode {
                0 => {
                    set_vec2(gl, &prog, "cellSize", p.cell_size);
                    set_vec2(gl, &prog, "invCellSize", [1.0 / p.cell_size[0], 1.0 / p.cell_size[1]]);
                    set_f32(gl, &prog, "g", p.g);
                    set_sampler_unit(gl, &prog, "bathymetrySampler", 0);
                    set_sampler_unit(gl, &prog, "surfaceSampler", 1);
                    set_sampler_unit(gl, &prog, "momentumSampler", 2);
                }
                1 => {
                    set_vec2(gl, &prog, "invCellSize", [1.0 / p.cell_size[0], 1.0 / p.cell_size[1]]);
                    set_sampler_unit(gl, &prog, "bathymetrySampler", 0);
                    set_sampler_unit(gl, &prog, "surfaceSampler", 1);
                    set_sampler_unit(gl, &prog, "momentumSampler", 2);
                    if fused != 0 {
                        if has_snow != 0 {
                            set_sampler_unit(gl, &prog, "snowSampler", 3);
                        }
                        if use_water != 0 {
                            set_sampler_unit(gl, &prog, "waterSampler", 4);
                        }
                    }
                }
                _ => {
                    set_sampler_unit(gl, &prog, "bathymetrySampler", 0);
                    set_sampler_unit(gl, &prog, "surfaceSampler", 1);
                }
            }
            Ok(prog)
        };
        let depth_locs = |prog: &Program| DepthLocs {
            step_size: loc(gl, prog, "stepSize"),
            snow_line: loc(gl, prog, "snowLine"),
            snow_melt: loc(gl, prog, "snowMelt"),
            constant_precip: loc(gl, prog, "constantPrecip"),
        };

        let flux = build(0, 0, 0, 0)?;
        let flux_locs = FluxLocs { step_size: loc(gl, &flux, "stepSize"), attenuation: loc(gl, &flux, "attenuation") };
        let depth_pure = build(1, 0, 0, 0)?;
        let depth_pure_locs = depth_locs(&depth_pure);
        let depth_const = build(1, 1, 0, 0)?;
        let depth_const_locs = depth_locs(&depth_const);
        let depth_water = build(1, 1, 0, 1)?;
        let depth_water_locs = depth_locs(&depth_water);
        let depth_const_snow = build(1, 1, 1, 0)?;
        let depth_const_snow_locs = depth_locs(&depth_const_snow);
        let depth_water_snow = build(1, 1, 1, 1)?;
        let depth_water_snow_locs = depth_locs(&depth_water_snow);
        let max_depth = build(2, 0, 0, 0)?;
        let max_depth_locs = MaxDepthLocs { max_coord: loc(gl, &max_depth, "maxCoord"), from_surface: loc(gl, &max_depth, "fromSurface") };

        let byte_cap = REDUCE_CPU_THRESHOLD * REDUCE_CPU_THRESHOLD * 4;
        let pbo = unsafe {
            let b0 = gl.create_buffer()?;
            let b1 = gl.create_buffer()?;
            for b in [b0, b1] {
                gl.bind_buffer(glow::PIXEL_PACK_BUFFER, Some(b));
                gl.buffer_data_size(glow::PIXEL_PACK_BUFFER, byte_cap as i32, glow::STREAM_READ);
            }
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
            [b0, b1]
        };

        let programs = EcoPrograms {
            bathy_update,
            init_dry,
            flux,
            flux_locs,
            depth_pure,
            depth_pure_locs,
            depth_const,
            depth_const_locs,
            depth_water,
            depth_water_locs,
            depth_const_snow,
            depth_const_snow_locs,
            depth_water_snow,
            depth_water_snow_locs,
            max_depth,
            max_depth_locs,
        };
        Ok(EcoBackend {
            size: p.size,
            cell_min: p.cell_size[0].min(p.cell_size[1]),
            g: p.g,
            surface,
            momentum,
            cur_s: 0,
            cur_m: 0,
            max_h,
            max_h_fb,
            integration_fb,
            programs,
            read_buf: vec![0.0; REDUCE_CPU_THRESHOLD * REDUCE_CPU_THRESHOLD],
            pbo,
            fences: [None, None],
            pbo_counts: [0, 0],
            pbo_write: 0,
            cached_max_h: None,
            last_max_h: 0.0,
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
        for i in 0..2u32 {
            target2(gl, &self.integration_fb, i, 2 + i, Some(self.size));
            unsafe { gl.draw_arrays(glow::TRIANGLE_FAN, 0, 4) };
        }
        unsafe {
            gl.bind_vertex_array(None);
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        }
        self.cur_s = 0;
        self.cur_m = 0;
        self.cached_max_h = None;
        self.last_max_h = 0.0;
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
    }

    fn reduce_max_h(&mut self, gl: &glow::Context, bathy: glow::Texture) -> (usize, usize) {
        let mut reduced = self.size;
        let mut first = true;
        let mut current = 0usize;
        self.programs.max_depth.bind(gl);
        bind_unit(gl, 0, bathy);
        while first || reduced.0 > REDUCE_CPU_THRESHOLD || reduced.1 > REDUCE_CPU_THRESHOLD {
            let next = (reduced.0.div_ceil(REDUCE_TILE), reduced.1.div_ceil(REDUCE_TILE));
            let dst = if first { 0 } else { 1 - current };
            unsafe {
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.max_h_fb[dst].id));
                gl.viewport(0, 0, next.0 as i32, next.1 as i32);
                gl.uniform_2_i32(self.programs.max_depth_locs.max_coord.as_ref(), (reduced.0 - 1) as i32, (reduced.1 - 1) as i32);
                gl.uniform_1_i32(self.programs.max_depth_locs.from_surface.as_ref(), i32::from(first));
            }
            let src = if first { self.surface[self.cur_s] } else { self.max_h[current] };
            bind_unit(gl, 1, src);
            unsafe { gl.draw_arrays(glow::TRIANGLE_FAN, 0, 4) };
            reduced = next;
            current = dst;
            first = false;
        }
        reduced
    }

    fn poll_pbo_max(&mut self, gl: &glow::Context) -> Option<f32> {
        let mut latest = None;
        for slot in [self.pbo_write, 1 - self.pbo_write] {
            let Some(f) = self.fences[slot] else { continue };
            let status = unsafe { gl.client_wait_sync(f, 0, 0) };
            if status == glow::ALREADY_SIGNALED || status == glow::CONDITION_SATISFIED {
                let count = self.pbo_counts[slot].min(self.read_buf.len());
                unsafe {
                    gl.delete_sync(f);
                    gl.bind_buffer(glow::PIXEL_PACK_BUFFER, Some(self.pbo[slot]));
                    let bytes = std::slice::from_raw_parts_mut(self.read_buf.as_mut_ptr().cast::<u8>(), count * 4);
                    gl.get_buffer_sub_data(glow::PIXEL_PACK_BUFFER, 0, bytes);
                    gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
                }
                self.fences[slot] = None;
                let mut best = 0.0f32;
                for &v in &self.read_buf[..count] {
                    if v > best {
                        best = v;
                    }
                }
                latest = Some(best);
            }
        }
        latest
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
        if max_steps == 0 || total <= 1.0e-8 {
            return 0;
        }
        let has_rain_disc = adders.rain.is_some();
        if has_rain_disc {
            target1(gl, water_fb, 0, Some(self.size));
            unsafe { gl.clear_buffer_f32_slice(glow::COLOR, 0, &[water_deposit, 0.0, 0.0, 0.0]) };
            draw_adders(gl, 1.0, adders, culling);
        }
        let precip_rate = water_deposit + adders.global;

        unsafe { gl.bind_vertex_array(Some(quad_vao)) };

        // Measure max_h (sync in deterministic mode, async PBO in live mode).
        if !sync_cfl {
            if let Some(mh) = self.poll_pbo_max(gl) {
                self.cached_max_h = Some(mh);
                self.last_max_h = mh;
            }
        }
        let reduced = self.reduce_max_h(gl, bathy);
        let max_h = if sync_cfl || self.cached_max_h.is_none() {
            let count = reduced.0 * reduced.1;
            let slice = &mut self.read_buf[..count];
            unsafe {
                let bytes = std::slice::from_raw_parts_mut(slice.as_mut_ptr().cast::<u8>(), count * 4);
                gl.read_buffer(glow::COLOR_ATTACHMENT0);
                gl.read_pixels(0, 0, reduced.0 as i32, reduced.1 as i32, glow::RED, glow::FLOAT, glow::PixelPackData::Slice(Some(bytes)));
            }
            let mut best = 0.0f32;
            for &v in slice.iter() {
                if v > best {
                    best = v;
                }
            }
            self.cached_max_h = Some(best);
            self.last_max_h = best;
            best
        } else {
            let slot = self.pbo_write;
            if let Some(old) = self.fences[slot].take() {
                unsafe { gl.delete_sync(old) };
            }
            unsafe {
                gl.read_buffer(glow::COLOR_ATTACHMENT0);
                gl.pixel_store_i32(glow::PACK_ALIGNMENT, 1);
                gl.bind_buffer(glow::PIXEL_PACK_BUFFER, Some(self.pbo[slot]));
                gl.read_pixels(0, 0, reduced.0 as i32, reduced.1 as i32, glow::RED, glow::FLOAT, glow::PixelPackData::BufferOffset(0));
                gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
                self.fences[slot] = gl.fence_sync(glow::SYNC_GPU_COMMANDS_COMPLETE, 0).ok();
            }
            self.pbo_counts[slot] = reduced.0 * reduced.1;
            self.pbo_write = 1 - slot;
            // Conservative headroom for async depth growth while raining.
            self.cached_max_h.unwrap_or(1.0).max(0.5)
        };

        // Bates (2010) / de Almeida (2012) CFL: alpha * dx / sqrt(g * h_max).
        let cfl_dt = 0.50 * self.cell_min / (self.g * max_h.max(0.05)).sqrt();
        let mut steps = 0u32;
        while steps < max_steps && total > 1.0e-8 {
            let step = cfl_dt.min(total);
            let atten = atten_fn(step);
            let cs = self.cur_s;
            let cm = self.cur_m;
            let dst_m = 1 - cm;
            let dst_s = 1 - cs;

            // Pass 1: Staggered face discharges (qx, qy).
            target1(gl, &self.integration_fb, 2 + dst_m as u32, Some(self.size));
            self.programs.flux.bind(gl);
            unsafe {
                gl.uniform_1_f32(self.programs.flux_locs.step_size.as_ref(), step);
                gl.uniform_1_f32(self.programs.flux_locs.attenuation.as_ref(), atten);
            }
            bind_unit(gl, 0, bathy);
            bind_unit(gl, 1, self.surface[cs]);
            bind_unit(gl, 2, self.momentum[cm]);
            unsafe { gl.draw_arrays(glow::TRIANGLE_FAN, 0, 4) };
            self.cur_m = dst_m;

            // Pass 2: Continuity height update (+ optional precip/snow).
            let constant_precip = precip_rate * step;
            let need_update = has_rain_disc || has_snow || constant_precip != 0.0;
            if !need_update {
                target1(gl, &self.integration_fb, dst_s as u32, None);
                self.programs.depth_pure.bind(gl);
                unsafe { gl.uniform_1_f32(self.programs.depth_pure_locs.step_size.as_ref(), step) };
                bind_unit(gl, 0, bathy);
                bind_unit(gl, 1, self.surface[cs]);
                bind_unit(gl, 2, self.momentum[dst_m]);
                unsafe { gl.draw_arrays(glow::TRIANGLE_FAN, 0, 4) };
            } else if !has_snow {
                let (prog, locs) = if has_rain_disc {
                    (&self.programs.depth_water, &self.programs.depth_water_locs)
                } else {
                    (&self.programs.depth_const, &self.programs.depth_const_locs)
                };
                target1(gl, &self.integration_fb, dst_s as u32, None);
                prog.bind(gl);
                unsafe {
                    gl.uniform_1_f32(locs.step_size.as_ref(), step);
                    if !has_rain_disc {
                        gl.uniform_1_f32(locs.constant_precip.as_ref(), constant_precip);
                    }
                }
                bind_unit(gl, 0, bathy);
                bind_unit(gl, 1, self.surface[cs]);
                bind_unit(gl, 2, self.momentum[dst_m]);
                if has_rain_disc {
                    bind_unit(gl, 4, water_tex);
                }
                unsafe { gl.draw_arrays(glow::TRIANGLE_FAN, 0, 4) };
            } else {
                let s = *current_snow;
                let (prog, locs) = if has_rain_disc {
                    (&self.programs.depth_water_snow, &self.programs.depth_water_snow_locs)
                } else {
                    (&self.programs.depth_const_snow, &self.programs.depth_const_snow_locs)
                };
                target2(gl, &self.integration_fb, dst_s as u32, 4 + 1 - s as u32, None);
                prog.bind(gl);
                unsafe {
                    gl.uniform_1_f32(locs.step_size.as_ref(), step);
                    gl.uniform_1_f32(locs.snow_line.as_ref(), snow_line);
                    gl.uniform_1_f32(locs.snow_melt.as_ref(), snow_melt * step);
                    if !has_rain_disc {
                        gl.uniform_1_f32(locs.constant_precip.as_ref(), constant_precip);
                    }
                }
                bind_unit(gl, 0, bathy);
                bind_unit(gl, 1, self.surface[cs]);
                bind_unit(gl, 2, self.momentum[dst_m]);
                bind_unit(gl, 3, snow[s]);
                if has_rain_disc {
                    bind_unit(gl, 4, water_tex);
                }
                unsafe { gl.draw_arrays(glow::TRIANGLE_FAN, 0, 4) };
                *current_snow = 1 - s;
            }
            self.cur_s = dst_s;
            total -= step;
            steps += 1;
        }
        unsafe { gl.bind_vertex_array(None) };
        steps
    }

    pub fn delete(&mut self, gl: &glow::Context) {
        self.programs.delete(gl);
        self.max_h_fb[0].delete(gl);
        self.max_h_fb[1].delete(gl);
        self.integration_fb.delete(gl);
        unsafe {
            for f in self.fences.iter_mut().filter_map(Option::take) {
                gl.delete_sync(f);
            }
            for b in self.pbo {
                gl.delete_buffer(b);
            }
            for t in self.surface.into_iter().chain(self.momentum).chain(self.max_h) {
                gl.delete_texture(t);
            }
        }
    }
}
