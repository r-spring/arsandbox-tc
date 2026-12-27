// AR Sandbox TC: exact G1 reference RGBA32F Kurganov-Petrova fragment solver backend.
// Kept bit-for-bit faithful for `--cpp-edge-walls` / `waterSolver = "reference"` parity tests.
// Copyright (C) 2026 the AR Sandbox TC authors. Based on WaterTable2.cpp by Oliver Kreylos (GPL 2+).

use super::{
    bind_unit, loc, set_f32, set_ivec2, set_sampler_unit, set_vec2, target1, target2, Adders, Edges, MaxStepLocs, RkLocs, SharedParams, StepLocs,
    REDUCE_CPU_THRESHOLD, REDUCE_TILE,
};
use crate::gl::{self, glow, Framebuffer, Program};
use glow::HasContext;
use std::path::Path;

struct RefPrograms {
    bathymetry: Program,
    derivative_measure: Program,
    euler: Program,
    euler_locs: StepLocs,
    deriv_euler: Program,
    deriv_euler_locs: StepLocs,
    max_step_deriv: Program,
    max_step_deriv_locs: MaxStepLocs,
    max_step: Program,
    max_step_locs: MaxStepLocs,
    deriv_rk_pure: Program,
    deriv_rk_pure_locs: RkLocs,
    deriv_rk_const: Program,
    deriv_rk_const_locs: RkLocs,
    deriv_rk_water: Program,
    deriv_rk_water_locs: RkLocs,
}

impl RefPrograms {
    fn delete(&self, gl: &glow::Context) {
        self.bathymetry.delete(gl);
        self.derivative_measure.delete(gl);
        self.euler.delete(gl);
        self.deriv_euler.delete(gl);
        self.max_step_deriv.delete(gl);
        self.max_step.delete(gl);
        self.deriv_rk_pure.delete(gl);
        self.deriv_rk_const.delete(gl);
        self.deriv_rk_water.delete(gl);
    }
}

pub(super) struct ReferenceBackend {
    size: (usize, usize),
    quantity: [glow::Texture; 3],
    current_quantity: usize,
    derivative: glow::Texture,
    max_step: [glow::Texture; 2],
    derivative_fb: Framebuffer,
    max_step_fb: [Framebuffer; 2],
    integration_fb: Framebuffer,
    programs: RefPrograms,
    cfl_read_buf: Vec<f32>,
    max_step_size: f32,
}

impl ReferenceBackend {
    pub fn new(gl: &glow::Context, shaders: &Path, pass_vs: &str, p: &SharedParams, snow: [glow::Texture; 2]) -> Result<Self, String> {
        let (w, h) = p.size;
        let r0 = (w.div_ceil(REDUCE_TILE).max(1), h.div_ceil(REDUCE_TILE).max(1));
        let r1 = (r0.0.div_ceil(REDUCE_TILE).max(1), r0.1.div_ceil(REDUCE_TILE).max(1));
        let tex = |internal: u32, tw: usize, th: usize, format: u32, fill: &[f32]| {
            let data: Vec<f32> = fill.iter().copied().cycle().take(tw * th * fill.len()).collect();
            gl::rect_texture(gl, internal, tw, th, format, glow::FLOAT, Some(gl::bytes_of(&data)))
        };
        let q0 = [p.floor, 0.0, 0.0, 0.0];
        let quantity = [
            tex(glow::RGBA32F, w, h, glow::RGBA, &q0)?,
            tex(glow::RGBA32F, w, h, glow::RGBA, &q0)?,
            tex(glow::RGBA32F, w, h, glow::RGBA, &q0)?,
        ];
        let derivative = tex(glow::RGBA32F, w, h, glow::RGBA, &[0.0; 4])?;
        let max_step = [
            tex(glow::R32F, r0.0, r0.1, glow::RED, &[10000.0])?,
            tex(glow::R32F, r1.0, r1.1, glow::RED, &[10000.0])?,
        ];

        let derivative_fb = Framebuffer::new(gl, &[derivative], None)?;
        let max_step_fb = [Framebuffer::new(gl, &[max_step[0]], None)?, Framebuffer::new(gl, &[max_step[1]], None)?];
        let integration_fb = Framebuffer::new(gl, &[quantity[0], quantity[1], quantity[2], snow[0], snow[1]], None)?;

        let pass_def = |label: &str, file: &str, defines: &str| -> Result<Program, String> {
            let fs = gl::shader_source(shaders, file)?;
            Program::new(gl, label, &[gl::GLSL_VERSION, pass_vs], &[gl::GLSL_VERSION, defines, &fs])
        };

        let bathymetry = pass_def("Water2BathymetryUpdateShader", "Water2BathymetryUpdateShader.fs", "")?;
        bathymetry.bind(gl);
        set_sampler_unit(gl, &bathymetry, "oldBathymetrySampler", 0);
        set_sampler_unit(gl, &bathymetry, "newBathymetrySampler", 1);
        set_sampler_unit(gl, &bathymetry, "quantitySampler", 2);

        let exact_g1 = u32::from(p.edges == Edges::CppWalls);
        let edge_mode = p.edges.shader_mode();
        let deriv_src = gl::shader_source(shaders, "Water2SlopeAndFluxAndDerivativeShader.fs")?;
        let init_deriv = |step_mode: u32, measure: u32, fused: u32, use_water: u32| -> Result<Program, String> {
            let defs = format!(
                "#define STEP_MODE {step_mode}\n#define MEASURE_STEP {measure}\n#define EXACT_G1 {exact_g1}\n#define EDGE_MODE {edge_mode}\n#define FUSED_UPDATE {fused}\n#define USE_WATER_TEX {use_water}\n"
            );
            let prog = Program::new(gl, "Water2SlopeAndFluxAndDerivativeShader", &[gl::GLSL_VERSION, pass_vs], &[gl::GLSL_VERSION, &defs, &deriv_src])?;
            prog.bind(gl);
            set_vec2(gl, &prog, "cellSize", p.cell_size);
            set_vec2(gl, &prog, "halfCellSize", [p.cell_size[0] * 0.5, p.cell_size[1] * 0.5]);
            set_vec2(gl, &prog, "invCellSize", [1.0 / p.cell_size[0], 1.0 / p.cell_size[1]]);
            set_f32(gl, &prog, "theta", p.theta);
            set_f32(gl, &prog, "halfTheta", p.theta * 0.5);
            set_f32(gl, &prog, "g", p.g);
            set_f32(gl, &prog, "halfG", p.g * 0.5);
            set_f32(gl, &prog, "epsilon", p.epsilon);
            set_f32(gl, &prog, "hDesing", p.h_desing);
            set_vec2(gl, &prog, "maxPropagationSpeed", p.max_propagation_speed);
            set_ivec2(gl, &prog, "bMax", p.b_max);
            set_ivec2(gl, &prog, "qMax", p.q_max);
            set_sampler_unit(gl, &prog, "bathymetrySampler", 0);
            set_sampler_unit(gl, &prog, "quantitySampler", 1);
            if step_mode == 2 {
                set_sampler_unit(gl, &prog, "quantityOrigSampler", 2);
                if fused != 0 {
                    set_sampler_unit(gl, &prog, "snowSampler", 3);
                    if use_water != 0 {
                        set_sampler_unit(gl, &prog, "waterSampler", 4);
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

        let derivative_measure = init_deriv(0, 1, 0, 0)?;
        let deriv_euler = init_deriv(1, 0, 0, 0)?;
        let deriv_euler_locs = StepLocs { step_size: loc(gl, &deriv_euler, "stepSize"), attenuation: loc(gl, &deriv_euler, "attenuation") };
        let deriv_rk_pure = init_deriv(2, 0, 0, 0)?;
        let deriv_rk_pure_locs = rk_locs_of(&deriv_rk_pure);
        let deriv_rk_const = init_deriv(2, 0, 1, 0)?;
        let deriv_rk_const_locs = rk_locs_of(&deriv_rk_const);
        let deriv_rk_water = init_deriv(2, 0, 1, 1)?;
        let deriv_rk_water_locs = rk_locs_of(&deriv_rk_water);

        let init_max_step = |from_deriv: u32| -> Result<(Program, MaxStepLocs), String> {
            let defs = format!("#define FROM_DERIVATIVE {from_deriv}\n");
            let prog = pass_def("Water2MaxStepSizeShader", "Water2MaxStepSizeShader.fs", &defs)?;
            prog.bind(gl);
            set_sampler_unit(gl, &prog, "maxStepSizeSampler", 0);
            let locs = MaxStepLocs { max_coord: loc(gl, &prog, "maxCoord") };
            Ok((prog, locs))
        };
        let (max_step_deriv, max_step_deriv_locs) = init_max_step(1)?;
        let (max_step_prog, max_step_locs) = init_max_step(0)?;

        let euler = pass_def("Water2EulerStepShader", "Water2EulerStepShader.fs", "")?;
        euler.bind(gl);
        set_sampler_unit(gl, &euler, "quantitySampler", 0);
        set_sampler_unit(gl, &euler, "derivativeSampler", 1);
        let euler_locs = StepLocs { step_size: loc(gl, &euler, "stepSize"), attenuation: loc(gl, &euler, "attenuation") };

        let programs = RefPrograms {
            bathymetry,
            derivative_measure,
            euler,
            euler_locs,
            deriv_euler,
            deriv_euler_locs,
            max_step_deriv,
            max_step_deriv_locs,
            max_step: max_step_prog,
            max_step_locs,
            deriv_rk_pure,
            deriv_rk_pure_locs,
            deriv_rk_const,
            deriv_rk_const_locs,
            deriv_rk_water,
            deriv_rk_water_locs,
        };
        Ok(ReferenceBackend {
            size: p.size,
            quantity,
            current_quantity: 0,
            derivative,
            max_step,
            derivative_fb,
            max_step_fb,
            integration_fb,
            programs,
            cfl_read_buf: vec![0.0; REDUCE_CPU_THRESHOLD * REDUCE_CPU_THRESHOLD],
            max_step_size: 1.0,
        })
    }

    pub fn current_surface(&self) -> glow::Texture {
        self.quantity[self.current_quantity]
    }

    pub fn clear(&mut self, gl: &glow::Context, floor: f32) {
        let clear = [floor, 0.0, 0.0, 0.0];
        for i in 0..3 {
            target1(gl, &self.integration_fb, i, Some(self.size));
            unsafe { gl.clear_buffer_f32_slice(glow::COLOR, 0, &clear) };
        }
        self.current_quantity = 0;
        unsafe { gl.bind_framebuffer(glow::FRAMEBUFFER, None) };
    }

    pub fn update_bathymetry(&mut self, gl: &glow::Context, old_b: glow::Texture, new_b: glow::Texture, quad_vao: glow::VertexArray) {
        let (old_q, new_q) = (self.current_quantity, 1 - self.current_quantity);
        target1(gl, &self.integration_fb, new_q as u32, Some(self.size));
        self.programs.bathymetry.bind(gl);
        bind_unit(gl, 0, old_b);
        bind_unit(gl, 1, new_b);
        bind_unit(gl, 2, self.quantity[old_q]);
        unsafe {
            gl.bind_vertex_array(Some(quad_vao));
            gl.draw_arrays(glow::TRIANGLE_FAN, 0, 4);
            gl.bind_vertex_array(None);
        }
        self.current_quantity = new_q;
    }

    fn measure_derivative(&mut self, gl: &glow::Context, bathy: glow::Texture, q: usize) -> f32 {
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.derivative_fb.id));
            gl.viewport(0, 0, self.size.0 as i32, self.size.1 as i32);
        }
        self.programs.derivative_measure.bind(gl);
        bind_unit(gl, 0, bathy);
        bind_unit(gl, 1, self.quantity[q]);
        unsafe { gl.draw_arrays(glow::TRIANGLE_FAN, 0, 4) };

        let mut reduced = self.size;
        let mut first = true;
        let mut current = 0usize;
        while first || reduced.0 > REDUCE_CPU_THRESHOLD || reduced.1 > REDUCE_CPU_THRESHOLD {
            let next = (reduced.0.div_ceil(REDUCE_TILE), reduced.1.div_ceil(REDUCE_TILE));
            let dst = if first { 0 } else { 1 - current };
            unsafe {
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.max_step_fb[dst].id));
                gl.viewport(0, 0, next.0 as i32, next.1 as i32);
            }
            let (prog, locs, src) = if first {
                (&self.programs.max_step_deriv, &self.programs.max_step_deriv_locs, self.derivative)
            } else {
                (&self.programs.max_step, &self.programs.max_step_locs, self.max_step[current])
            };
            prog.bind(gl);
            unsafe {
                gl.uniform_2_i32(locs.max_coord.as_ref(), (reduced.0 - 1) as i32, (reduced.1 - 1) as i32);
            }
            bind_unit(gl, 0, src);
            unsafe { gl.draw_arrays(glow::TRIANGLE_FAN, 0, 4) };
            reduced = next;
            current = dst;
            first = false;
        }
        let count = reduced.0 * reduced.1;
        let slice = &mut self.cfl_read_buf[..count];
        unsafe {
            let bytes = std::slice::from_raw_parts_mut(slice.as_mut_ptr().cast::<u8>(), count * 4);
            gl.read_buffer(glow::COLOR_ATTACHMENT0);
            gl.read_pixels(0, 0, reduced.0 as i32, reduced.1 as i32, glow::RED, glow::FLOAT, glow::PixelPackData::Slice(Some(bytes)));
        }
        let mut best = self.max_step_size;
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
        edges: Edges,
        has_snow: bool,
        water_deposit: f32,
        snow_line: f32,
        snow_melt: f32,
        adders: &Adders,
        culling: bool,
        mut atten_fn: impl FnMut(f32) -> f32,
        mut draw_adders: impl FnMut(&glow::Context, f32, &Adders, bool),
    ) -> u32 {
        let mut steps = 0u32;
        let mut safe = 0.0f32;
        while steps < max_steps && total > 1.0e-8 {
            let force = amortize_cfl && steps > 0;
            self.max_step_size = if force { if safe < total { safe } else { total } } else { total };
            let cur = self.current_quantity;
            unsafe { gl.bind_vertex_array(Some(quad_vao)) };

            let step = if !force {
                let s = self.measure_derivative(gl, bathy, cur);
                let atten = atten_fn(s);
                target1(gl, &self.integration_fb, 2, Some(self.size));
                self.programs.euler.bind(gl);
                unsafe {
                    gl.uniform_1_f32(self.programs.euler_locs.step_size.as_ref(), s);
                    gl.uniform_1_f32(self.programs.euler_locs.attenuation.as_ref(), atten);
                }
                bind_unit(gl, 0, self.quantity[cur]);
                bind_unit(gl, 1, self.derivative);
                unsafe { gl.draw_arrays(glow::TRIANGLE_FAN, 0, 4) };
                s
            } else {
                let s = self.max_step_size;
                let atten = atten_fn(s);
                target1(gl, &self.integration_fb, 2, Some(self.size));
                self.programs.deriv_euler.bind(gl);
                unsafe {
                    gl.uniform_1_f32(self.programs.deriv_euler_locs.step_size.as_ref(), s);
                    gl.uniform_1_f32(self.programs.deriv_euler_locs.attenuation.as_ref(), atten);
                }
                bind_unit(gl, 0, bathy);
                bind_unit(gl, 1, self.quantity[cur]);
                unsafe { gl.draw_arrays(glow::TRIANGLE_FAN, 0, 4) };
                s
            };
            let atten = atten_fn(step);

            let has_rain_disc = adders.rain.is_some();
            let constant_precip = water_deposit * step + adders.global * step;
            if has_rain_disc {
                target1(gl, water_fb, 0, None);
                unsafe { gl.clear_buffer_f32_slice(glow::COLOR, 0, &[water_deposit * step, 0.0, 0.0, 0.0]) };
                draw_adders(gl, step, adders, culling);
                unsafe { gl.bind_vertex_array(Some(quad_vao)) };
            }
            let need_update = has_rain_disc || has_snow || constant_precip != 0.0 || edges == Edges::CppWalls;
            let s = *current_snow;
            if !need_update {
                target1(gl, &self.integration_fb, 1 - cur as u32, None);
                self.programs.deriv_rk_pure.bind(gl);
                unsafe {
                    gl.uniform_1_f32(self.programs.deriv_rk_pure_locs.step_size.as_ref(), step);
                    gl.uniform_1_f32(self.programs.deriv_rk_pure_locs.attenuation.as_ref(), atten);
                }
                bind_unit(gl, 0, bathy);
                bind_unit(gl, 1, self.quantity[2]);
                bind_unit(gl, 2, self.quantity[cur]);
                unsafe { gl.draw_arrays(glow::TRIANGLE_FAN, 0, 4) };
                self.current_quantity = 1 - cur;
            } else {
                let (prog, locs) = if has_rain_disc {
                    (&self.programs.deriv_rk_water, &self.programs.deriv_rk_water_locs)
                } else {
                    (&self.programs.deriv_rk_const, &self.programs.deriv_rk_const_locs)
                };
                target2(gl, &self.integration_fb, 1 - cur as u32, 3 + 1 - s as u32, None);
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
                bind_unit(gl, 1, self.quantity[2]);
                bind_unit(gl, 2, self.quantity[cur]);
                bind_unit(gl, 3, snow[s]);
                if has_rain_disc {
                    bind_unit(gl, 4, water_tex);
                }
                unsafe { gl.draw_arrays(glow::TRIANGLE_FAN, 0, 4) };
                *current_snow = 1 - s;
                self.current_quantity = 1 - cur;
            }
            unsafe { gl.bind_vertex_array(None) };

            if !force {
                safe = step * 0.8;
            }
            total -= step;
            steps += 1;
        }
        steps
    }

    pub fn delete(&self, gl: &glow::Context) {
        self.programs.delete(gl);
        self.derivative_fb.delete(gl);
        self.max_step_fb[0].delete(gl);
        self.max_step_fb[1].delete(gl);
        self.integration_fb.delete(gl);
        unsafe {
            for t in self.quantity.into_iter().chain(self.max_step).chain([self.derivative]) {
                gl.delete_texture(t);
            }
        }
    }
}
