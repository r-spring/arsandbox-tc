// AR Sandbox TC: animation layers over the sand. Each layer is a Shadertoy-style fragment shader (`mainImage`), as
// the fork's ShadertoyAdapter runs them, drawn into one slice of a texture array that covers the box; the surface
// shader then blends the slices over the sand colours (SurfaceAddLayers.fs).
// Copyright (C) 2026 the AR Sandbox TC authors. After ShadertoyAdapter.cpp and SurfaceAddShadertoy.fs, our C++
// additions to the AR Sandbox by Dr. Oliver Kreylos, https://github.com/vrui-vr/arsandbox (GPL 2 or later).
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use crate::boxlayout::BoxLayout;
use crate::geom::{self, Mat4};
use crate::gl::{self, Framebuffer, Program};
use crate::terrain::Terrain;
use crate::water::{base_transform, ortho};
use glow::HasContext;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Layers drawn at once; more in a world are left out.
pub const MAX_LAYERS: usize = 8;
/// shortcut: one fixed size for every layer picture (the fork's default); make it a setting if a slow PC needs less.
const SIZE: (usize, usize) = (640, 480);

/// How a layer goes over the sand: the fork's toy blend modes, in its numbering.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Blend {
    /// Adds light: for glowing patterns.
    #[default]
    Add,
    /// Lightens without blowing out as fast as add.
    Screen,
    /// Replaces the sand colour.
    Mix,
    /// Darkens: for shadow patterns.
    Multiply,
    /// Bright parts of the pattern become windows onto it.
    Portal,
    /// Relights and tints the sand, keeping its colours readable.
    SoftLight,
    /// Bends the colour map's bands along the pattern.
    Warp,
}

impl Blend {
    pub const ALL: [Blend; 7] = [Blend::Add, Blend::Screen, Blend::Mix, Blend::Multiply, Blend::Portal, Blend::SoftLight, Blend::Warp];
}

fn one() -> f32 {
    1.0
}
fn yes() -> bool {
    true
}

/// One layer as a world file and the editor hold it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Layer {
    /// An animation's name: its file name without `.fs`, in one of the animation folders.
    pub animation: String,
    #[serde(default)]
    pub blend: Blend,
    /// 0 to 1.
    #[serde(default = "one")]
    pub opacity: f32,
    /// How fast the animation runs; 1 is its own speed.
    #[serde(default = "one")]
    pub speed: f32,
    /// Shown only where the sand is between these heights, in cm; everywhere when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heights: Option<[f64; 2]>,
    #[serde(default = "yes")]
    pub on: bool,
}

impl Layer {
    pub fn new(animation: &str) -> Layer {
        Layer { animation: animation.into(), blend: Blend::Add, opacity: 1.0, speed: 1.0, heights: None, on: true }
    }
}

/// The surface shader's view of the layers drawn this frame.
pub struct LayerLook {
    /// Camera space to the layer pictures' 0-1 coordinates.
    pub transform: Mat4,
    pub texture: glow::Texture,
    pub size: [f32; 2],
    /// Per layer: opacity, blend mode, lowest and highest height as colour map coordinates.
    pub params: Vec<[f32; 4]>,
}

const FULL_SCREEN_VS: &str = "void main(){vec2 p=vec2(float((gl_VertexID<<1)&2),float(gl_VertexID&2));gl_Position=vec4(p*2.0-1.0,0.0,1.0);}\n";

/// What the fork's adapter gives every toy, in GLSL 3.30. `texture2D` is the GLSL 1.20 name the toys use.
const TOY_HEADER: &str = "#define texture2D texture
uniform vec3 iResolution;
uniform float iTime;
uniform float iTimeDelta;
uniform float iFrameRate;
uniform int iFrame;
uniform vec4 iMouse;
uniform vec4 iDate;
uniform float iSampleRate;
uniform float iChannelTime[4];
uniform vec3 iChannelResolution[4];
uniform sampler2D iChannel0;
uniform sampler2D iChannel1;
uniform sampler2D iChannel2;
uniform sampler2D iChannel3;
uniform vec4 sandboxParams0;
out vec4 tcFragColor;
#line 1
";
const TOY_MAIN: &str = "\nvoid main(){vec4 color=vec4(0.0);mainImage(color,gl_FragCoord.xy);tcFragColor=vec4(color.rgb,1.0);}\n";

/// The fork's "water" channel: depth over `norm.y` in red, the flow over `norm.x` around 0.5 in green and blue.
const WATER_FS: &str = "uniform sampler2DRect quantitySampler;
uniform sampler2DRect bathymetrySampler;
#ifdef WATER_SOA
uniform sampler2DRect momentumSampler;
#endif
uniform vec2 waterSize;
uniform vec2 outSize;
uniform vec2 norm;
out vec4 fragColor;
void main(){vec2 src=gl_FragCoord.xy/outSize*waterSize;
#ifdef WATER_SOA
float w=texture(quantitySampler,src).r;vec2 m=texture(momentumSampler,src).rg;
#else
vec4 raw=texture(quantitySampler,src);float w=raw.r;vec2 m=raw.gb;
#endif
float b=texture(bathymetrySampler,src-vec2(0.5)).r;float depth=clamp((w-b)/max(norm.y,0.0001),0.0,1.0);
vec2 flow=clamp(m*0.5/max(abs(norm.x),0.0001)+vec2(0.5),vec2(0.0),vec2(1.0));fragColor=vec4(depth,flow,1.0);}
";

const SAND_FS: &str = "uniform sampler2DRect heightSampler;
uniform vec2 range;
out vec4 fragColor;
void main(){float h=clamp((texture(heightSampler,gl_FragCoord.xy).r-range.x)/(range.y-range.x),0.0,1.0);fragColor=vec4(h,h,h,1.0);}
";

/// Compiles one animation file into a program.
pub fn compile(gl: &glow::Context, name: &str, source: &str) -> Result<Program, String> {
    Program::new(gl, name, &[gl::GLSL_VERSION, FULL_SCREEN_VS], &[gl::GLSL_VERSION, TOY_HEADER, source, TOY_MAIN])
}

/// The water simulation's current grids and their size in cells, for the water channel.
pub struct WaterGrids {
    pub quantity: glow::Texture,
    /// Separate SoA momentum texture (`RG32F`); `None` when using packed `RGBA32F` Reference solver.
    pub momentum: Option<glow::Texture>,
    pub bathymetry: glow::Texture,
    pub size: (usize, usize),
}

struct LayerProgram {
    program: Program,
    uses_sand: bool,
    uses_water: bool,
    uses_prev: bool,
    i_time: Option<glow::UniformLocation>,
    i_time_delta: Option<glow::UniformLocation>,
    i_frame_rate: Option<glow::UniformLocation>,
    i_frame: Option<glow::UniformLocation>,
    i_date: Option<glow::UniformLocation>,
    sandbox_params0: Option<glow::UniformLocation>,
}

impl LayerProgram {
    fn new(gl: &glow::Context, program: Program) -> LayerProgram {
        let (w, h) = SIZE;
        program.bind(gl);
        unsafe {
            if let Some(l) = program.uniform_location("iResolution") {
                gl.uniform_3_f32(Some(l), w as f32, h as f32, 1.0);
            }
            if let Some(l) = program.uniform_location("iMouse") {
                gl.uniform_4_f32(Some(l), w as f32 / 2.0, h as f32 / 2.0, 0.0, 0.0);
            }
            if let Some(l) = program.uniform_location("iSampleRate") {
                gl.uniform_1_f32(Some(l), 44100.0);
            }
            if let Some(l) = program.uniform_location("iChannelResolution") {
                let res = [256.0, 256.0, 1.0, w as f32, h as f32, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0];
                gl.uniform_3_f32_slice(Some(l), &res);
            }
            for (unit, name) in [(0, "iChannel0"), (1, "iChannel1"), (2, "iChannel2"), (3, "iChannel3")] {
                if let Some(l) = program.uniform_location(name) {
                    gl.uniform_1_i32(Some(l), unit);
                }
            }
        }
        let u = |n: &str| program.uniform_location(n).cloned();
        let uses_sand = program.uniform_location("iChannel1").is_some();
        let uses_water = program.uniform_location("iChannel2").is_some();
        let uses_prev = program.uniform_location("iChannel3").is_some();
        LayerProgram {
            i_time: u("iTime"),
            i_time_delta: u("iTimeDelta"),
            i_frame_rate: u("iFrameRate"),
            i_frame: u("iFrame"),
            i_date: u("iDate"),
            sandbox_params0: u("sandboxParams0"),
            program,
            uses_sand,
            uses_water,
            uses_prev,
        }
    }
}

struct PreviousSlot {
    tex: glow::Texture,
    /// Index into `Layers::programs` of the animation currently stored here, so switching animations clears stale trails.
    program_idx: usize,
}

/// The layer pictures and what draws them. The animations' channels are fixed, as every animation of the fork
/// expects them: 0 noise, 1 the sand's height, 2 the water, 3 the layer's own previous picture.
pub struct Layers {
    array: glow::Texture,
    fb: glow::Framebuffer,
    vao: glow::VertexArray,
    /// iChannel0: fixed noise, as the fork's default channel 0.
    noise: glow::Texture,
    /// The sand's height over the box in cm, and the same as 0-1 grey for iChannel1 (the fork's "bathymetry").
    height: glow::Texture,
    height_fb: Framebuffer,
    sand: glow::Texture,
    sand_fb: glow::Framebuffer,
    sand_program: Program,
    sand_range_loc: Option<glow::UniformLocation>,
    sand_key: Option<(u64, [u32; 2])>,
    water: glow::Texture,
    water_fb: glow::Framebuffer,
    water_program: Program,
    water_size_loc: Option<glow::UniformLocation>,
    water_norm_loc: Option<glow::UniformLocation>,
    water_soa_program: Program,
    water_soa_size_loc: Option<glow::UniformLocation>,
    water_soa_norm_loc: Option<glow::UniformLocation>,
    water_sampler: glow::Sampler,
    water_cleared: bool,
    /// The water channel's full depth and flow, in cm and cm²/s (the fork's defaults).
    water_norm: [f32; 2],
    /// Each layer slot's previous picture (allocated lazily only for animations that read `iChannel3`).
    previous: [Option<PreviousSlot>; MAX_LAYERS],
    previous_fb: glow::Framebuffer,
    height_pmv: Mat4,
    transform: Mat4,
    floor: f32,
    /// Compiled animations by lower-case name; a missing or failed one keeps its error until `reload`.
    programs: Vec<(String, Result<LayerProgram, String>)>,
    last_time: Option<f64>,
    frame: i32,
}

fn texture_2d(gl: &glow::Context, w: usize, h: usize, data: Option<&[u8]>, wrap: u32) -> Result<glow::Texture, String> {
    unsafe {
        let t = gl.create_texture()?;
        gl.bind_texture(glow::TEXTURE_2D, Some(t));
        for (p, v) in [(glow::TEXTURE_MIN_FILTER, glow::LINEAR), (glow::TEXTURE_MAG_FILTER, glow::LINEAR), (glow::TEXTURE_WRAP_S, wrap), (glow::TEXTURE_WRAP_T, wrap)] {
            gl.tex_parameter_i32(glow::TEXTURE_2D, p, v as i32);
        }
        gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, w as i32, h as i32, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(data));
        gl.bind_texture(glow::TEXTURE_2D, None);
        Ok(t)
    }
}

fn framebuffer(gl: &glow::Context, attach: impl Fn(&glow::Context)) -> Result<glow::Framebuffer, String> {
    unsafe {
        let fb = gl.create_framebuffer()?;
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fb));
        attach(gl);
        let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
        gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        if status != glow::FRAMEBUFFER_COMPLETE {
            gl.delete_framebuffer(fb);
            return Err(format!("The graphics driver cannot draw the animation layers (frame buffer status {status:#x})."));
        }
        Ok(fb)
    }
}

impl Layers {
    /// `elevation` is the range of sand heights the sandbox shows, in cm.
    pub fn new(gl: &glow::Context, layout: &BoxLayout, elevation: (f64, f64)) -> Result<Layers, String> {
        let (w, h) = SIZE;
        // The box as the water grid covers it (Water::new): the largest rectangle inside the corners.
        let (base, _, bpc) = base_transform(layout);
        let bb = bpc.map(|p| geom::transform_point(&base, p));
        let (x0, y0) = (bb[0][0].max(bb[2][0]), bb[0][1].max(bb[1][1]));
        let (x1, y1) = (bb[1][0].min(bb[3][0]), bb[2][1].min(bb[3][1]));
        if !(x1 > x0 && y1 > y0) {
            return Err("The box corners do not enclose an area for the animation layers.".into());
        }
        let height_pmv = geom::mul(&ortho(x0, x1, y0, y1, -elevation.1, -elevation.0), &base);
        let mut uv = geom::IDENTITY;
        uv[0][0] = 1.0 / (x1 - x0);
        uv[0][3] = -x0 / (x1 - x0);
        uv[1][1] = 1.0 / (y1 - y0);
        uv[1][3] = -y0 / (y1 - y0);
        let transform = geom::mul(&uv, &base);

        // xorshift: the same noise every run, so pictures of test runs repeat.
        let mut seed = 0x9e37_79b9u32;
        let noise_bytes: Vec<u8> = (0..256 * 256 * 4)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                (seed >> 24) as u8
            })
            .collect();
        let noise = texture_2d(gl, 256, 256, Some(&noise_bytes), glow::REPEAT)?;
        let sand = texture_2d(gl, w, h, None, glow::CLAMP_TO_EDGE)?;
        let height = gl::rect_texture(gl, glow::R32F, w, h, glow::RED, glow::FLOAT, None)?;
        let height_fb = Framebuffer::new(gl, &[height], None)?;
        let sand_fb = framebuffer(gl, |gl| unsafe { gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(sand), 0) })?;
        let array = unsafe {
            let t = gl.create_texture()?;
            gl.bind_texture(glow::TEXTURE_2D_ARRAY, Some(t));
            for (p, v) in [(glow::TEXTURE_MIN_FILTER, glow::LINEAR), (glow::TEXTURE_MAG_FILTER, glow::LINEAR), (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE), (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE)] {
                gl.tex_parameter_i32(glow::TEXTURE_2D_ARRAY, p, v as i32);
            }
            gl.tex_image_3d(glow::TEXTURE_2D_ARRAY, 0, glow::RGBA8 as i32, w as i32, h as i32, MAX_LAYERS as i32, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
            gl.bind_texture(glow::TEXTURE_2D_ARRAY, None);
            t
        };
        let fb = framebuffer(gl, |gl| unsafe { gl.framebuffer_texture_layer(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, Some(array), 0, 0) })?;
        let sand_program = Program::new(gl, "animation height", &[gl::GLSL_VERSION, FULL_SCREEN_VS], &[gl::GLSL_VERSION, SAND_FS])?;
        sand_program.bind(gl);
        sand_program.int(gl, "heightSampler", 0);
        let sand_range_loc = sand_program.uniform_location("range").cloned();
        let water = texture_2d(gl, w, h, None, glow::CLAMP_TO_EDGE)?;
        let water_fb = framebuffer(gl, |gl| unsafe { gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(water), 0) })?;
        let water_program = Program::new(gl, "animation water", &[gl::GLSL_VERSION, FULL_SCREEN_VS], &[gl::GLSL_VERSION, WATER_FS])?;
        water_program.bind(gl);
        water_program.int(gl, "quantitySampler", 0);
        water_program.int(gl, "bathymetrySampler", 1);
        water_program.vec2(gl, "outSize", [w as f32, h as f32]);
        let water_size_loc = water_program.uniform_location("waterSize").cloned();
        let water_norm_loc = water_program.uniform_location("norm").cloned();
        let water_soa_program = Program::new(
            gl,
            "animation water soa",
            &[gl::GLSL_VERSION, FULL_SCREEN_VS],
            &[gl::GLSL_VERSION, "#define WATER_SOA 1\n", WATER_FS],
        )?;
        water_soa_program.bind(gl);
        water_soa_program.int(gl, "quantitySampler", 0);
        water_soa_program.int(gl, "bathymetrySampler", 1);
        water_soa_program.int(gl, "momentumSampler", 2);
        water_soa_program.vec2(gl, "outSize", [w as f32, h as f32]);
        let water_soa_size_loc = water_soa_program.uniform_location("waterSize").cloned();
        let water_soa_norm_loc = water_soa_program.uniform_location("norm").cloned();
        let water_sampler = unsafe {
            let s = gl.create_sampler()?;
            gl.sampler_parameter_i32(s, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
            gl.sampler_parameter_i32(s, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
            gl.sampler_parameter_i32(s, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
            gl.sampler_parameter_i32(s, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
            s
        };
        let previous_fb = unsafe { gl.create_framebuffer()? };
        let vao = unsafe { gl.create_vertex_array()? };
        Ok(Layers {
            array,
            fb,
            vao,
            noise,
            height,
            height_fb,
            sand,
            sand_fb,
            sand_program,
            sand_range_loc,
            sand_key: None,
            water,
            water_fb,
            water_program,
            water_size_loc,
            water_norm_loc,
            water_soa_program,
            water_soa_size_loc,
            water_soa_norm_loc,
            water_sampler,
            water_cleared: false,
            water_norm: [1.0, 1.0],
            previous: std::array::from_fn(|_| None),
            previous_fb,
            height_pmv,
            transform,
            floor: elevation.0 as f32,
            programs: Vec::new(),
            last_time: None,
            frame: 0,
        })
    }

    fn draw_full(&self, gl: &glow::Context) {
        unsafe {
            gl.bind_vertex_array(Some(self.vao));
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
            gl.bind_vertex_array(None);
        }
    }

    fn program_index(&mut self, gl: &glow::Context, name: &str, find: &impl Fn(&str) -> Option<PathBuf>) -> usize {
        if let Some(idx) = self.programs.iter().position(|(k, _)| {
            if name.is_ascii() && k.is_ascii() {
                k.eq_ignore_ascii_case(name)
            } else {
                *k == name.to_lowercase()
            }
        }) {
            return idx;
        }
        let key = name.to_lowercase();
        let res = (|| {
            let path = find(name).ok_or_else(|| format!("There is no animation called {name}."))?;
            let source = std::fs::read_to_string(&path).map_err(|e| format!("Cannot read the animation {}: {e}", path.display()))?;
            compile(gl, name, &source).map(|p| LayerProgram::new(gl, p))
        })();
        self.programs.push((key, res));
        self.programs.len() - 1
    }

    /// Forgets the compiled animations, so changed files are read again.
    pub fn reload(&mut self, gl: &glow::Context) {
        for (_, p) in self.programs.drain(..) {
            if let Ok(lp) = p {
                lp.program.delete(gl);
            }
        }
        for slot in &mut self.previous {
            if let Some(prev) = slot.take() {
                unsafe { gl.delete_texture(prev.tex) };
            }
        }
    }

    /// Releases all OpenGL resources owned by the layer renderer.
    pub fn delete(&mut self, gl: &glow::Context) {
        self.reload(gl);
        self.height_fb.delete(gl);
        self.sand_program.delete(gl);
        self.water_program.delete(gl);
        self.water_soa_program.delete(gl);
        unsafe {
            gl.delete_sampler(self.water_sampler);
            gl.delete_framebuffer(self.fb);
            gl.delete_framebuffer(self.sand_fb);
            gl.delete_framebuffer(self.water_fb);
            gl.delete_framebuffer(self.previous_fb);
            gl.delete_texture(self.array);
            gl.delete_texture(self.noise);
            gl.delete_texture(self.height);
            gl.delete_texture(self.sand);
            gl.delete_texture(self.water);
            gl.delete_vertex_array(self.vao);
        }
    }

    /// Draws this frame's layer pictures. `find` gives an animation's file by name; `range` is the colour map's
    /// height range, which the heights are measured against. Returns the surface shader's view of them, `None`
    /// when no layer is on, and the errors of this frame's layers that cannot be drawn.
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        gl: &glow::Context,
        terrain: &Terrain,
        water: Option<WaterGrids>,
        layers: &[Layer],
        time: f64,
        range: (f64, f64),
        find: impl Fn(&str) -> Option<PathBuf>,
    ) -> (Option<LayerLook>, Vec<String>) {
        let mut active: [Option<&Layer>; MAX_LAYERS] = [None; MAX_LAYERS];
        let mut active_count = 0usize;
        for l in layers.iter().filter(|l| l.on && l.opacity > 0.0).take(MAX_LAYERS) {
            active[active_count] = Some(l);
            active_count += 1;
        }
        let mut errors = Vec::new();
        if active_count == 0 {
            self.last_time = None;
            return (None, errors);
        }
        let (w, h) = SIZE;
        let delta = self.last_time.map_or(0.0, |t| (time - t).max(0.0));
        self.last_time = Some(time);
        self.frame += 1;

        // Resolve/compile active programs first so we can skip unused sand/water channel passes.
        let mut prog_indices = [0usize; MAX_LAYERS];
        let mut needs_sand = false;
        let mut needs_water = false;
        for i in 0..active_count {
            let layer = active[i].unwrap();
            let idx = self.program_index(gl, &layer.animation, &find);
            prog_indices[i] = idx;
            if let Ok(lp) = &self.programs[idx].1 {
                needs_sand |= lp.uses_sand;
                needs_water |= lp.uses_water;
            }
        }

        unsafe {
            gl.disable(glow::DEPTH_TEST);
            gl.viewport(0, 0, w as i32, h as i32);
        }
        if needs_sand {
            let sand_key = (terrain.depth_version(), [(range.0 as f32).to_bits(), (range.1 as f32).to_bits()]);
            if self.sand_key != Some(sand_key) {
                unsafe {
                    // The sand's height, then as grey for the animations.
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.height_fb.id));
                    gl.clear_buffer_f32_slice(glow::COLOR, 0, &[self.floor, 0.0, 0.0, 1.0]);
                }
                terrain.draw_elevation(gl, &self.height_pmv);
                unsafe { gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.sand_fb)) };
                self.sand_program.bind(gl);
                unsafe {
                    gl.active_texture(glow::TEXTURE0);
                    gl.bind_texture(glow::TEXTURE_RECTANGLE, Some(self.height));
                    gl.uniform_2_f32_slice(self.sand_range_loc.as_ref(), &[range.0 as f32, range.1 as f32]);
                }
                self.draw_full(gl);
                self.sand_key = Some(sand_key);
            }
        }
        if needs_water {
            match water {
                Some(g) => {
                    unsafe { gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.water_fb)) };
                    if let Some(mom) = g.momentum {
                        self.water_soa_program.bind(gl);
                        unsafe {
                            gl.active_texture(glow::TEXTURE0);
                            gl.bind_texture(glow::TEXTURE_RECTANGLE, Some(g.quantity));
                            gl.bind_sampler(0, Some(self.water_sampler));
                            gl.active_texture(glow::TEXTURE1);
                            gl.bind_texture(glow::TEXTURE_RECTANGLE, Some(g.bathymetry));
                            gl.bind_sampler(1, Some(self.water_sampler));
                            gl.active_texture(glow::TEXTURE2);
                            gl.bind_texture(glow::TEXTURE_RECTANGLE, Some(mom));
                            gl.bind_sampler(2, Some(self.water_sampler));
                            gl.uniform_2_f32_slice(self.water_soa_size_loc.as_ref(), &[g.size.0 as f32, g.size.1 as f32]);
                            gl.uniform_2_f32_slice(self.water_soa_norm_loc.as_ref(), &self.water_norm);
                        }
                        self.draw_full(gl);
                        unsafe {
                            for unit in 0..=2 {
                                gl.bind_sampler(unit, None);
                            }
                        }
                    } else {
                        self.water_program.bind(gl);
                        unsafe {
                            gl.active_texture(glow::TEXTURE0);
                            gl.bind_texture(glow::TEXTURE_RECTANGLE, Some(g.quantity));
                            gl.bind_sampler(0, Some(self.water_sampler));
                            gl.active_texture(glow::TEXTURE1);
                            gl.bind_texture(glow::TEXTURE_RECTANGLE, Some(g.bathymetry));
                            gl.bind_sampler(1, Some(self.water_sampler));
                            gl.uniform_2_f32_slice(self.water_size_loc.as_ref(), &[g.size.0 as f32, g.size.1 as f32]);
                            gl.uniform_2_f32_slice(self.water_norm_loc.as_ref(), &self.water_norm);
                        }
                        self.draw_full(gl);
                        unsafe {
                            gl.bind_sampler(0, None);
                            gl.bind_sampler(1, None);
                        }
                    }
                    self.water_cleared = false;
                }
                None if !self.water_cleared => {
                    unsafe {
                        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.water_fb));
                        gl.clear_buffer_f32_slice(glow::COLOR, 0, &[0.0, 0.0, 0.0, 1.0]);
                    }
                    self.water_cleared = true;
                }
                None => {}
            }
        }

        let mut params = Vec::with_capacity(active_count);
        let inv_range = 1.0 / (range.1 - range.0);
        let tex = |v: f64| ((v - range.0) * inv_range) as f32;
        let fps = if delta > 0.0 { (1.0 / delta) as f32 } else { 30.0 };
        unsafe { gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.fb)) };
        for i in 0..active_count {
            let layer = active[i].unwrap();
            let idx = prog_indices[i];
            let band = layer.heights.map_or([-1.0e9, 1.0e9], |[a, b]| [tex(a), tex(b)]);
            params.push([layer.opacity.clamp(0.0, 1.0), Blend::ALL.iter().position(|b| *b == layer.blend).unwrap_or(0) as f32, band[0], band[1]]);
            let lp = match &self.programs[idx].1 {
                Ok(lp) => lp,
                Err(e) => {
                    errors.push(e.clone());
                    // Not drawn, so not blended either: a black slice would still bend the colours in warp mode.
                    params[i][0] = 0.0;
                    continue;
                }
            };
            unsafe {
                gl.framebuffer_texture_layer(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, Some(self.array), 0, i as i32);
            }
            let prev_tex = if lp.uses_prev {
                let slot = &mut self.previous[i];
                let need_clear = slot.as_ref().is_none_or(|p| p.program_idx != idx);
                if slot.is_none() {
                    if let Ok(tex) = texture_2d(gl, w, h, None, glow::CLAMP_TO_EDGE) {
                        *slot = Some(PreviousSlot { tex, program_idx: idx });
                    }
                }
                if let Some(p) = slot.as_mut() {
                    if need_clear {
                        p.program_idx = idx;
                        unsafe {
                            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(self.previous_fb));
                            gl.framebuffer_texture_2d(glow::DRAW_FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(p.tex), 0);
                            gl.clear_buffer_f32_slice(glow::COLOR, 0, &[0.0, 0.0, 0.0, 1.0]);
                            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.fb));
                        }
                    }
                    Some(p.tex)
                } else {
                    None
                }
            } else {
                None
            };

            lp.program.bind(gl);
            let speed = layer.speed as f64;
            unsafe {
                if let Some(l) = &lp.i_time {
                    gl.uniform_1_f32(Some(l), (time * speed) as f32);
                }
                if let Some(l) = &lp.i_time_delta {
                    gl.uniform_1_f32(Some(l), (delta * speed) as f32);
                }
                if let Some(l) = &lp.i_frame_rate {
                    gl.uniform_1_f32(Some(l), fps);
                }
                if let Some(l) = &lp.i_frame {
                    gl.uniform_1_i32(Some(l), self.frame);
                }
                if let Some(l) = &lp.i_date {
                    gl.uniform_4_f32(Some(l), 0.0, 0.0, 0.0, time as f32);
                }
                if let Some(l) = &lp.sandbox_params0 {
                    gl.uniform_4_f32(Some(l), params[i][0], params[i][1], 0.0, 0.0);
                }
                gl.active_texture(glow::TEXTURE0);
                gl.bind_texture(glow::TEXTURE_2D, Some(self.noise));
                if lp.uses_sand {
                    gl.active_texture(glow::TEXTURE1);
                    gl.bind_texture(glow::TEXTURE_2D, Some(self.sand));
                }
                if lp.uses_water {
                    gl.active_texture(glow::TEXTURE2);
                    gl.bind_texture(glow::TEXTURE_2D, Some(self.water));
                }
                if let Some(pt) = prev_tex {
                    gl.active_texture(glow::TEXTURE3);
                    gl.bind_texture(glow::TEXTURE_2D, Some(pt));
                }
            }
            self.draw_full(gl);
            // Kept for the next frame's channel 3 only if this animation reads it.
            if let Some(pt) = prev_tex {
                unsafe {
                    gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(self.previous_fb));
                    gl.framebuffer_texture_2d(glow::DRAW_FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(pt), 0);
                    gl.blit_framebuffer(0, 0, w as i32, h as i32, 0, 0, w as i32, h as i32, glow::COLOR_BUFFER_BIT, glow::NEAREST);
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.fb));
                }
            }
        }
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            gl.active_texture(glow::TEXTURE0);
            gl.enable(glow::DEPTH_TEST);
        }
        (Some(LayerLook { transform: self.transform, texture: self.array, size: [w as f32, h as f32], params }), errors)
    }
}
