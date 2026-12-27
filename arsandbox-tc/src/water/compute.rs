// AR Sandbox TC: Tier 2 OpenGL 4.3+ Compute Shader Kurganov-Petrova RK2 solver.
// Features: SoA R32F+RG32F textures, 16x16 + 2-cell halo (20x21 padded LDS shared memory),
// Brodtkorb et al. (2012) 3-step cooldown wet-tile early exit, GPU atomicMin CFL + 1x1x1 step resolver,
// and zero-stall async readback of step count / wetness in live mode.
// Copyright (C) 2026 the AR Sandbox TC authors (GPL 2 or later).

use super::{bind_unit, loc, set_f32, set_ivec2, set_sampler_unit, set_vec2, target1, Adders, SharedParams};
use crate::gl::{self, glow, Framebuffer, Program};
use glow::HasContext;
use std::path::Path;

const TILE_DIM: usize = 16;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct SimState {
    dt_min_bits: u32,
    step_size: f32,
    safe_dt: f32,
    remaining_time: f32,
    requested_step: f32,
    attenuation: f32,
    constant_precip: f32,
    snow_melt_step: f32,
    any_wet: u32,
    active_tiles: u32,
    steps_taken: u32,
    _pad0: u32,
}

fn state_bytes(s: &SimState) -> &[u8] {
    unsafe { std::slice::from_raw_parts((s as *const SimState).cast::<u8>(), std::mem::size_of::<SimState>()) }
}

fn state_bytes_mut(s: &mut SimState) -> &mut [u8] {
    unsafe { std::slice::from_raw_parts_mut((s as *mut SimState).cast::<u8>(), std::mem::size_of::<SimState>()) }
}

struct PrepareLocs {
    is_first: Option<glow::UniformLocation>,
    base_atten: Option<glow::UniformLocation>,
    precip_rate: Option<glow::UniformLocation>,
    snow_melt_rate: Option<glow::UniformLocation>,
    max_step_limit: Option<glow::UniformLocation>,
}

struct ComputePrograms {
    deriv_cfl: Program,
    prepare: Program,
    prepare_locs: PrepareLocs,
    euler_apply: Program,
    deriv_euler: Program,
    rk_pure: Program,
    rk_const: Program,
    rk_water: Program,
    rk_water_rain_bounds: Option<glow::UniformLocation>,
    rk_const_snow: Program,
    rk_const_snow_line: Option<glow::UniformLocation>,
    rk_water_snow: Program,
    rk_water_snow_line: Option<glow::UniformLocation>,
    rk_water_snow_rain_bounds: Option<glow::UniformLocation>,
    bathy_sync: Program,
    init_dry: Program,
}

impl ComputePrograms {
    fn delete(&self, gl: &glow::Context) {
        self.deriv_cfl.delete(gl);
        self.prepare.delete(gl);
        self.euler_apply.delete(gl);
        self.deriv_euler.delete(gl);
        self.rk_pure.delete(gl);
        self.rk_const.delete(gl);
        self.rk_water.delete(gl);
        self.rk_const_snow.delete(gl);
        self.rk_water_snow.delete(gl);
        self.bathy_sync.delete(gl);
        self.init_dry.delete(gl);
    }
}

pub(super) struct ComputeBackend {
    size: (usize, usize),
    tiles: (usize, usize),
    surface: [glow::Texture; 3],
    momentum: [glow::Texture; 3],
    deriv_w: glow::Texture,
    deriv_m: glow::Texture,
    cur_s: usize,
    cur_m: usize,
    sim_ssbo: glow::Buffer,
    tile_cool: [glow::Buffer; 2],
    cur_tile: usize,
    /// 2-slot async readback ring of 48-byte `SimState` copies (zero GPU stalls in live mode).
    read_ssbos: [glow::Buffer; 2],
    read_fences: [Option<glow::Fence>; 2],
    read_write: usize,
    cached_cfl: Option<f32>,
    pub last_any_wet: bool,
    pub last_active_tiles: u32,
    pub last_steps: u32,
    programs: ComputePrograms,
}

impl ComputeBackend {
    pub fn new(gl: &glow::Context, shaders: &Path, p: &SharedParams) -> Result<Self, String> {
        let (w, h) = p.size;
        let tiles = (w.div_ceil(TILE_DIM), h.div_ceil(TILE_DIM));
        let tile_count = tiles.0 * tiles.1;
        let tex = |internal: u32, format: u32, fill: &[f32]| {
            let data: Vec<f32> = fill.iter().copied().cycle().take(w * h * fill.len()).collect();
            gl::rect_texture(gl, internal, w, h, format, glow::FLOAT, Some(gl::bytes_of(&data)))
        };
        let surface = [
            tex(glow::R32F, glow::RED, &[p.floor])?,
            tex(glow::R32F, glow::RED, &[p.floor])?,
            tex(glow::R32F, glow::RED, &[p.floor])?,
        ];
        let momentum = [
            tex(glow::RG32F, glow::RG, &[0.0, 0.0])?,
            tex(glow::RG32F, glow::RG, &[0.0, 0.0])?,
            tex(glow::RG32F, glow::RG, &[0.0, 0.0])?,
        ];
        let deriv_w = tex(glow::R32F, glow::RED, &[0.0])?;
        let deriv_m = tex(glow::RG32F, glow::RG, &[0.0, 0.0])?;

        let (sim_ssbo, tile_cool, read_ssbos) = unsafe {
            let sim = gl.create_buffer()?;
            gl.bind_buffer(glow::SHADER_STORAGE_BUFFER, Some(sim));
            let init_sim = SimState::default();
            gl.buffer_data_u8_slice(glow::SHADER_STORAGE_BUFFER, state_bytes(&init_sim), glow::DYNAMIC_DRAW);

            let zeros = vec![0u8; tile_count * 4];
            let t0 = gl.create_buffer()?;
            gl.bind_buffer(glow::SHADER_STORAGE_BUFFER, Some(t0));
            gl.buffer_data_u8_slice(glow::SHADER_STORAGE_BUFFER, &zeros, glow::DYNAMIC_COPY);
            let t1 = gl.create_buffer()?;
            gl.bind_buffer(glow::SHADER_STORAGE_BUFFER, Some(t1));
            gl.buffer_data_u8_slice(glow::SHADER_STORAGE_BUFFER, &zeros, glow::DYNAMIC_COPY);

            let r0 = gl.create_buffer()?;
            gl.bind_buffer(glow::SHADER_STORAGE_BUFFER, Some(r0));
            gl.buffer_data_u8_slice(glow::SHADER_STORAGE_BUFFER, state_bytes(&init_sim), glow::STREAM_READ);
            let r1 = gl.create_buffer()?;
            gl.bind_buffer(glow::SHADER_STORAGE_BUFFER, Some(r1));
            gl.buffer_data_u8_slice(glow::SHADER_STORAGE_BUFFER, state_bytes(&init_sim), glow::STREAM_READ);
            gl.bind_buffer(glow::SHADER_STORAGE_BUFFER, None);
            (sim, [t0, t1], [r0, r1])
        };

        let src = gl::shader_source(shaders, "Water2Compute.cs")?;
        let edge_mode = p.edges.shader_mode();
        let build = |pass_mode: u32, fused: u32, has_snow: u32, use_water: u32| -> Result<Program, String> {
            let defs = format!(
                "#define PASS_MODE {pass_mode}\n#define EDGE_MODE {edge_mode}\n#define FUSED_UPDATE {fused}\n#define HAS_SNOW {has_snow}\n#define USE_WATER_TEX {use_water}\n"
            );
            let prog = Program::compute(gl, "Water2Compute", &[gl::GLSL_COMPUTE_VERSION, &defs, &src])?;
            prog.bind(gl);
            if pass_mode != 1 {
                set_ivec2(gl, &prog, "bMax", p.b_max);
                set_ivec2(gl, &prog, "qMax", p.q_max);
                set_ivec2(gl, &prog, "tileGrid", [tiles.0 as i32, tiles.1 as i32]);
            }
            match pass_mode {
                1 => {}
                5 => {
                    set_sampler_unit(gl, &prog, "oldBathymetrySampler", 0);
                    set_sampler_unit(gl, &prog, "newBathymetrySampler", 1);
                    set_sampler_unit(gl, &prog, "surfaceSampler", 2);
                }
                6 => {
                    set_sampler_unit(gl, &prog, "bathymetrySampler", 0);
                }
                2 => {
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
                    if pass_mode == 4 {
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

        let deriv_cfl = build(0, 0, 0, 0)?;
        let prepare = build(1, 0, 0, 0)?;
        let prepare_locs = PrepareLocs {
            is_first: loc(gl, &prepare, "isFirstStep"),
            base_atten: loc(gl, &prepare, "baseAttenuation"),
            precip_rate: loc(gl, &prepare, "precipRate"),
            snow_melt_rate: loc(gl, &prepare, "snowMeltRate"),
            max_step_limit: loc(gl, &prepare, "maxStepLimit"),
        };
        let euler_apply = build(2, 0, 0, 0)?;
        let deriv_euler = build(3, 0, 0, 0)?;
        let rk_pure = build(4, 0, 0, 0)?;
        let rk_const = build(4, 1, 0, 0)?;
        let rk_water = build(4, 1, 0, 1)?;
        let rk_water_rain_bounds = loc(gl, &rk_water, "rainTileBounds");
        let rk_const_snow = build(4, 1, 1, 0)?;
        let rk_const_snow_line = loc(gl, &rk_const_snow, "snowLine");
        let rk_water_snow = build(4, 1, 1, 1)?;
        let rk_water_snow_line = loc(gl, &rk_water_snow, "snowLine");
        let rk_water_snow_rain_bounds = loc(gl, &rk_water_snow, "rainTileBounds");
        let bathy_sync = build(5, 0, 0, 0)?;
        let init_dry = build(6, 0, 0, 0)?;

        let programs = ComputePrograms {
            deriv_cfl,
            prepare,
            prepare_locs,
            euler_apply,
            deriv_euler,
            rk_pure,
            rk_const,
            rk_water,
            rk_water_rain_bounds,
            rk_const_snow,
            rk_const_snow_line,
            rk_water_snow,
            rk_water_snow_line,
            rk_water_snow_rain_bounds,
            bathy_sync,
            init_dry,
        };
        Ok(ComputeBackend {
            size: p.size,
            tiles,
            surface,
            momentum,
            deriv_w,
            deriv_m,
            cur_s: 0,
            cur_m: 0,
            sim_ssbo,
            tile_cool,
            cur_tile: 0,
            read_ssbos,
            read_fences: [None, None],
            read_write: 0,
            cached_cfl: None,
            last_any_wet: false,
            last_active_tiles: 0,
            last_steps: 0,
            programs,
        })
    }

    pub fn current_surface(&self) -> glow::Texture {
        self.surface[self.cur_s]
    }

    pub fn current_momentum(&self) -> glow::Texture {
        self.momentum[self.cur_m]
    }

    pub fn total_tiles(&self) -> u32 {
        (self.tiles.0 * self.tiles.1) as u32
    }

    pub fn init_dry(&mut self, gl: &glow::Context, bathy: glow::Texture) {
        self.programs.init_dry.bind(gl);
        bind_unit(gl, 0, bathy);
        unsafe {
            gl.bind_buffer_base(glow::SHADER_STORAGE_BUFFER, 0, Some(self.sim_ssbo));
            gl.bind_buffer_base(glow::SHADER_STORAGE_BUFFER, 2, Some(self.tile_cool[self.cur_tile]));
            for i in 0..3 {
                gl.bind_image_texture(i as u32, Some(self.surface[i]), 0, false, 0, glow::WRITE_ONLY, glow::R32F);
                gl.bind_image_texture(3 + i as u32, Some(self.momentum[i]), 0, false, 0, glow::WRITE_ONLY, glow::RG32F);
            }
            gl.dispatch_compute(self.tiles.0 as u32, self.tiles.1 as u32, 1);
            gl.memory_barrier(glow::SHADER_IMAGE_ACCESS_BARRIER_BIT | glow::TEXTURE_FETCH_BARRIER_BIT | glow::SHADER_STORAGE_BARRIER_BIT);
        }
        self.cur_s = 0;
        self.cur_m = 0;
        self.cached_cfl = None;
        self.last_any_wet = false;
        self.last_active_tiles = 0;
    }

    pub fn update_bathymetry(&mut self, gl: &glow::Context, old_b: glow::Texture, new_b: glow::Texture) {
        let dst_s = 1 - self.cur_s;
        self.programs.bathy_sync.bind(gl);
        bind_unit(gl, 0, old_b);
        bind_unit(gl, 1, new_b);
        bind_unit(gl, 2, self.surface[self.cur_s]);
        unsafe {
            gl.bind_buffer_base(glow::SHADER_STORAGE_BUFFER, 0, Some(self.sim_ssbo));
            gl.bind_buffer_base(glow::SHADER_STORAGE_BUFFER, 2, Some(self.tile_cool[self.cur_tile]));
            gl.bind_image_texture(0, Some(self.surface[dst_s]), 0, false, 0, glow::WRITE_ONLY, glow::R32F);
            gl.bind_image_texture(1, Some(self.surface[2]), 0, false, 0, glow::WRITE_ONLY, glow::R32F);
            gl.dispatch_compute(self.tiles.0 as u32, self.tiles.1 as u32, 1);
            gl.memory_barrier(glow::SHADER_IMAGE_ACCESS_BARRIER_BIT | glow::TEXTURE_FETCH_BARRIER_BIT | glow::SHADER_STORAGE_BARRIER_BIT);
        }
        self.cur_s = dst_s;
    }

    fn poll_async_state(&mut self, gl: &glow::Context) {
        for slot in [self.read_write, 1 - self.read_write] {
            let Some(fence) = self.read_fences[slot] else { continue };
            let status = unsafe { gl.client_wait_sync(fence, 0, 0) };
            if status == glow::ALREADY_SIGNALED || status == glow::CONDITION_SATISFIED {
                let mut st = SimState::default();
                unsafe {
                    gl.delete_sync(fence);
                    gl.bind_buffer(glow::COPY_READ_BUFFER, Some(self.read_ssbos[slot]));
                    gl.get_buffer_sub_data(glow::COPY_READ_BUFFER, 0, state_bytes_mut(&mut st));
                    gl.bind_buffer(glow::COPY_READ_BUFFER, None);
                }
                self.read_fences[slot] = None;
                let cfl = f32::from_bits(st.dt_min_bits);
                if cfl.is_finite() && cfl > 0.0 && cfl < 1.0e20 {
                    self.cached_cfl = Some(cfl);
                }
                self.last_any_wet = st.any_wet != 0;
                self.last_active_tiles = st.active_tiles;
                self.last_steps = st.steps_taken;
            }
        }
    }

    fn read_state_sync(&self, gl: &glow::Context) -> SimState {
        let mut st = SimState::default();
        unsafe {
            gl.bind_buffer(glow::SHADER_STORAGE_BUFFER, Some(self.sim_ssbo));
            gl.get_buffer_sub_data(glow::SHADER_STORAGE_BUFFER, 0, state_bytes_mut(&mut st));
            gl.bind_buffer(glow::SHADER_STORAGE_BUFFER, None);
        }
        st
    }

    fn write_state(&self, gl: &glow::Context, st: &SimState) {
        unsafe {
            gl.bind_buffer(glow::SHADER_STORAGE_BUFFER, Some(self.sim_ssbo));
            gl.buffer_sub_data_u8_slice(glow::SHADER_STORAGE_BUFFER, 0, state_bytes(st));
            gl.bind_buffer(glow::SHADER_STORAGE_BUFFER, None);
        }
    }

    fn reset_dt_min(&self, gl: &glow::Context) {
        let bits = 1.0e30f32.to_bits().to_ne_bytes();
        unsafe {
            gl.bind_buffer(glow::SHADER_STORAGE_BUFFER, Some(self.sim_ssbo));
            gl.buffer_sub_data_u8_slice(glow::SHADER_STORAGE_BUFFER, 0, &bits);
            gl.bind_buffer(glow::SHADER_STORAGE_BUFFER, None);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch_prepare(
        &self,
        gl: &glow::Context,
        is_first: bool,
        base_attenuation: f32,
        precip_rate: f32,
        snow_melt_rate: f32,
        max_step_limit: f32,
    ) {
        self.programs.prepare.bind(gl);
        unsafe {
            gl.uniform_1_i32(self.programs.prepare_locs.is_first.as_ref(), i32::from(is_first));
            gl.uniform_1_f32(self.programs.prepare_locs.base_atten.as_ref(), base_attenuation);
            gl.uniform_1_f32(self.programs.prepare_locs.precip_rate.as_ref(), precip_rate);
            gl.uniform_1_f32(self.programs.prepare_locs.snow_melt_rate.as_ref(), snow_melt_rate);
            gl.uniform_1_f32(self.programs.prepare_locs.max_step_limit.as_ref(), max_step_limit);
            gl.dispatch_compute(1, 1, 1);
            gl.memory_barrier(glow::SHADER_STORAGE_BARRIER_BIT);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch_rk(
        &mut self,
        gl: &glow::Context,
        bathy: glow::Texture,
        snow: [glow::Texture; 2],
        current_snow: &mut usize,
        water_tex: glow::Texture,
        has_rain_disc: bool,
        rain_tile_bounds: [i32; 4],
        has_snow: bool,
        precip_rate: f32,
        snow_line: f32,
    ) {
        let cs = self.cur_s;
        let cm = self.cur_m;
        let dst_s = 1 - cs;
        let dst_m = 1 - cm;
        let prev_t = self.cur_tile;
        let next_t = 1 - prev_t;
        let need_update = has_rain_disc || has_snow || precip_rate != 0.0;

        let prog = if !need_update {
            &self.programs.rk_pure
        } else if !has_snow {
            if has_rain_disc { &self.programs.rk_water } else { &self.programs.rk_const }
        } else if has_rain_disc {
            &self.programs.rk_water_snow
        } else {
            &self.programs.rk_const_snow
        };
        prog.bind(gl);
        bind_unit(gl, 0, bathy);
        bind_unit(gl, 1, self.surface[2]);
        bind_unit(gl, 2, self.momentum[2]);
        bind_unit(gl, 3, self.surface[cs]);
        bind_unit(gl, 4, self.momentum[cm]);
        unsafe {
            gl.bind_buffer_base(glow::SHADER_STORAGE_BUFFER, 1, Some(self.tile_cool[prev_t]));
            gl.bind_buffer_base(glow::SHADER_STORAGE_BUFFER, 2, Some(self.tile_cool[next_t]));
            gl.bind_image_texture(0, Some(self.surface[dst_s]), 0, false, 0, glow::WRITE_ONLY, glow::R32F);
            gl.bind_image_texture(1, Some(self.momentum[dst_m]), 0, false, 0, glow::WRITE_ONLY, glow::RG32F);
            if has_snow && need_update {
                let s = *current_snow;
                let loc = if has_rain_disc { &self.programs.rk_water_snow_line } else { &self.programs.rk_const_snow_line };
                gl.uniform_1_f32(loc.as_ref(), snow_line);
                bind_unit(gl, 5, snow[s]);
                gl.bind_image_texture(2, Some(snow[1 - s]), 0, false, 0, glow::WRITE_ONLY, glow::R32F);
                *current_snow = 1 - s;
            }
            if has_rain_disc {
                bind_unit(gl, 6, water_tex);
                let bounds_loc = if has_snow {
                    &self.programs.rk_water_snow_rain_bounds
                } else {
                    &self.programs.rk_water_rain_bounds
                };
                gl.uniform_4_i32(
                    bounds_loc.as_ref(),
                    rain_tile_bounds[0],
                    rain_tile_bounds[1],
                    rain_tile_bounds[2],
                    rain_tile_bounds[3],
                );
            }
            gl.dispatch_compute(self.tiles.0 as u32, self.tiles.1 as u32, 1);
            gl.memory_barrier(glow::SHADER_IMAGE_ACCESS_BARRIER_BIT | glow::TEXTURE_FETCH_BARRIER_BIT | glow::SHADER_STORAGE_BARRIER_BIT);
        }
        self.cur_s = dst_s;
        self.cur_m = dst_m;
        self.cur_tile = next_t;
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
        total: f32,
        max_steps: u32,
        amortize_cfl: bool,
        sync_cfl: bool,
        has_snow: bool,
        base_attenuation: f32,
        water_deposit: f32,
        snow_line: f32,
        snow_melt: f32,
        adders: &Adders,
        rain_tile_bounds: [i32; 4],
        culling: bool,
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
            unsafe {
                gl.bind_framebuffer(glow::FRAMEBUFFER, None);
                gl.memory_barrier(glow::TEXTURE_FETCH_BARRIER_BIT);
            }
        }
        let precip_rate = water_deposit + adders.global;

        if !sync_cfl {
            self.poll_async_state(gl);
        }

        // Initialize SimState on GPU (48 bytes).
        let init = SimState {
            dt_min_bits: 1.0e30f32.to_bits(),
            step_size: 0.0,
            safe_dt: 0.0,
            remaining_time: total,
            requested_step: total,
            attenuation: 1.0,
            constant_precip: 0.0,
            snow_melt_step: 0.0,
            any_wet: 0,
            active_tiles: 0,
            steps_taken: 0,
            _pad0: 0,
        };
        self.write_state(gl, &init);
        unsafe { gl.bind_buffer_base(glow::SHADER_STORAGE_BUFFER, 0, Some(self.sim_ssbo)) };

        // Helper closure-style macro via inline calls for step 0 measured pass.
        let (gx, gy) = (self.tiles.0 as u32, self.tiles.1 as u32);
        let run_measured_step = |this: &mut Self, current_snow: &mut usize| {
            let cs = this.cur_s;
            let cm = this.cur_m;
            this.programs.deriv_cfl.bind(gl);
            bind_unit(gl, 0, bathy);
            bind_unit(gl, 1, this.surface[cs]);
            bind_unit(gl, 2, this.momentum[cm]);
            unsafe {
                gl.bind_buffer_base(glow::SHADER_STORAGE_BUFFER, 1, Some(this.tile_cool[this.cur_tile]));
                gl.bind_image_texture(0, Some(this.deriv_w), 0, false, 0, glow::WRITE_ONLY, glow::R32F);
                gl.bind_image_texture(1, Some(this.deriv_m), 0, false, 0, glow::WRITE_ONLY, glow::RG32F);
                gl.dispatch_compute(gx, gy, 1);
                gl.memory_barrier(glow::SHADER_IMAGE_ACCESS_BARRIER_BIT | glow::TEXTURE_FETCH_BARRIER_BIT | glow::SHADER_STORAGE_BARRIER_BIT);
            }
            this.dispatch_prepare(gl, true, base_attenuation, precip_rate, snow_melt, total);

            this.programs.euler_apply.bind(gl);
            bind_unit(gl, 0, this.surface[cs]);
            bind_unit(gl, 1, this.momentum[cm]);
            bind_unit(gl, 2, this.deriv_w);
            bind_unit(gl, 3, this.deriv_m);
            unsafe {
                gl.bind_buffer_base(glow::SHADER_STORAGE_BUFFER, 1, Some(this.tile_cool[this.cur_tile]));
                gl.bind_image_texture(0, Some(this.surface[2]), 0, false, 0, glow::WRITE_ONLY, glow::R32F);
                gl.bind_image_texture(1, Some(this.momentum[2]), 0, false, 0, glow::WRITE_ONLY, glow::RG32F);
                gl.dispatch_compute(gx, gy, 1);
                gl.memory_barrier(glow::SHADER_IMAGE_ACCESS_BARRIER_BIT | glow::TEXTURE_FETCH_BARRIER_BIT);
            }
            this.dispatch_rk(gl, bathy, snow, current_snow, water_tex, has_rain_disc, rain_tile_bounds, has_snow, precip_rate, snow_line);
        };

        let run_amortized_step = |this: &mut Self, current_snow: &mut usize| {
            this.dispatch_prepare(gl, false, base_attenuation, precip_rate, snow_melt, total);
            let cs = this.cur_s;
            let cm = this.cur_m;
            this.programs.deriv_euler.bind(gl);
            bind_unit(gl, 0, bathy);
            bind_unit(gl, 1, this.surface[cs]);
            bind_unit(gl, 2, this.momentum[cm]);
            unsafe {
                gl.bind_buffer_base(glow::SHADER_STORAGE_BUFFER, 1, Some(this.tile_cool[this.cur_tile]));
                gl.bind_image_texture(0, Some(this.surface[2]), 0, false, 0, glow::WRITE_ONLY, glow::R32F);
                gl.bind_image_texture(1, Some(this.momentum[2]), 0, false, 0, glow::WRITE_ONLY, glow::RG32F);
                gl.dispatch_compute(gx, gy, 1);
                gl.memory_barrier(glow::SHADER_IMAGE_ACCESS_BARRIER_BIT | glow::TEXTURE_FETCH_BARRIER_BIT);
            }
            this.dispatch_rk(gl, bathy, snow, current_snow, water_tex, has_rain_disc, rain_tile_bounds, has_snow, precip_rate, snow_line);
        };

        if sync_cfl {
            // Deterministic test path: exact step count based on this frame's measured CFL.
            run_measured_step(self, current_snow);
            let st0 = self.read_state_sync(gl);
            let mut rem = st0.remaining_time;
            let safe_dt = st0.safe_dt;
            let mut steps = 1u32;
            while steps < max_steps && rem > 1.0e-8 {
                if amortize_cfl {
                    run_amortized_step(self, current_snow);
                    rem = (rem - safe_dt).max(0.0);
                } else {
                    self.reset_dt_min(gl);
                    run_measured_step(self, current_snow);
                    rem = self.read_state_sync(gl).remaining_time;
                }
                steps += 1;
            }
            let st_end = self.read_state_sync(gl);
            let cfl = f32::from_bits(st0.dt_min_bits);
            if cfl.is_finite() && cfl > 0.0 && cfl < 1.0e20 {
                self.cached_cfl = Some(cfl);
            }
            self.last_any_wet = st_end.any_wet != 0;
            self.last_active_tiles = st_end.active_tiles;
            self.last_steps = st_end.steps_taken;
            return st_end.steps_taken;
        }

        // Live zero-stall path: dispatch estimated step count; GPU clamps every step to THIS frame's exact CFL.
        let planned_steps = match self.cached_cfl {
            Some(cfl) if cfl > 0.0 && cfl < 1.0e10 => {
                let safe_est = (cfl * 0.8).max(1.0e-6);
                let rem_after_0 = (total - cfl).max(0.0);
                let extra = if rem_after_0 > 1.0e-8 { (rem_after_0 / safe_est).ceil() as u32 } else { 0 };
                // Add +1 headroom step so small frame-to-frame speedups still complete remaining_time cleanly.
                (1 + extra + u32::from(extra > 0)).clamp(1, max_steps)
            }
            _ => 1,
        };

        run_measured_step(self, current_snow);
        for _ in 1..planned_steps {
            if amortize_cfl {
                run_amortized_step(self, current_snow);
            } else {
                self.reset_dt_min(gl);
                run_measured_step(self, current_snow);
            }
        }

        // Queue async 48-byte copy to readback SSBO + fence (zero stall!).
        let slot = self.read_write;
        if let Some(old) = self.read_fences[slot].take() {
            unsafe { gl.delete_sync(old) };
        }
        unsafe {
            gl.bind_buffer(glow::COPY_READ_BUFFER, Some(self.sim_ssbo));
            gl.bind_buffer(glow::COPY_WRITE_BUFFER, Some(self.read_ssbos[slot]));
            gl.copy_buffer_sub_data(glow::COPY_READ_BUFFER, glow::COPY_WRITE_BUFFER, 0, 0, std::mem::size_of::<SimState>() as i32);
            gl.bind_buffer(glow::COPY_READ_BUFFER, None);
            gl.bind_buffer(glow::COPY_WRITE_BUFFER, None);
            self.read_fences[slot] = gl.fence_sync(glow::SYNC_GPU_COMMANDS_COMPLETE, 0).ok();
        }
        self.read_write = 1 - slot;
        planned_steps
    }

    pub fn delete(&mut self, gl: &glow::Context) {
        self.programs.delete(gl);
        unsafe {
            for f in self.read_fences.iter_mut().filter_map(Option::take) {
                gl.delete_sync(f);
            }
            for t in self.surface.into_iter().chain(self.momentum).chain([self.deriv_w, self.deriv_m]) {
                gl.delete_texture(t);
            }
            gl.delete_buffer(self.sim_ssbo);
            for b in self.tile_cool.into_iter().chain(self.read_ssbos) {
                gl.delete_buffer(b);
            }
        }
    }
}
