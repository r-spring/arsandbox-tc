// AR Sandbox TC: animation layers over the sand. Each layer is a Shadertoy-style fragment shader (`mainImage`), as
// the fork's ShadertoyAdapter runs them, drawn into one slice of a texture array that covers the box; the surface
// shader then blends the slices over the sand colours (SurfaceAddLayers.fs).
// Copyright (C) 2026 the AR Sandbox TC authors. After ShadertoyAdapter.cpp and SurfaceAddShadertoy.fs of the fork
// https://github.com/r-spring/arsandbox (GPL 2 or later).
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
use std::collections::HashMap;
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
uniform vec2 waterSize;
uniform vec2 outSize;
uniform vec2 norm;
out vec4 fragColor;
void main(){vec2 src=gl_FragCoord.xy/outSize*waterSize;vec4 raw=texture(quantitySampler,src);
float b=texture(bathymetrySampler,src-vec2(0.5)).r;float depth=clamp((raw.r-b)/max(norm.y,0.0001),0.0,1.0);
vec2 flow=clamp(raw.gb*0.5/max(abs(norm.x),0.0001)+vec2(0.5),vec2(0.0),vec2(1.0));fragColor=vec4(depth,flow,1.0);}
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
    pub bathymetry: glow::Texture,
    pub size: (usize, usize),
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
    water: glow::Texture,
    water_fb: glow::Framebuffer,
    water_program: Program,
    /// The water channel's full depth and flow, in cm and cm²/s (the fork's defaults, scaled with the box).
    water_norm: [f32; 2],
    /// Each layer slot's previous picture, and the frame buffer that copies it.
    previous: Vec<glow::Texture>,
    previous_fb: glow::Framebuffer,
    height_pmv: Mat4,
    transform: Mat4,
    floor: f32,
    /// Compiled animations by file; an error is kept so it is reported once.
    programs: HashMap<PathBuf, Result<Program, String>>,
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
            return Err(format!("The graphics driver cannot draw the animation layers (frame buffer status {status:#x})."));
        }
        Ok(fb)
    }
}

/// Sets a uniform the animation may have left out (the compiler drops unused ones).
fn uniform(gl: &glow::Context, p: &Program, name: &str, set: impl Fn(&glow::UniformLocation)) {
    if let Some(l) = unsafe { gl.get_uniform_location(p.id, name) } {
        set(&l);
    }
}

impl Layers {
    /// `elevation` is the range of sand heights the sandbox shows, in cm; `scale` is scaleFactor / 100.
    pub fn new(gl: &glow::Context, layout: &BoxLayout, elevation: (f64, f64), scale: f64) -> Result<Layers, String> {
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
        let water = texture_2d(gl, w, h, None, glow::CLAMP_TO_EDGE)?;
        let water_fb = framebuffer(gl, |gl| unsafe { gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(water), 0) })?;
        let water_program = Program::new(gl, "animation water", &[gl::GLSL_VERSION, FULL_SCREEN_VS], &[gl::GLSL_VERSION, WATER_FS])?;
        let zero = vec![0u8; w * h * 4];
        let previous = (0..MAX_LAYERS).map(|_| texture_2d(gl, w, h, Some(&zero), glow::CLAMP_TO_EDGE)).collect::<Result<Vec<_>, _>>()?;
        let previous_fb = framebuffer(gl, |gl| unsafe { gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(previous[0]), 0) })?;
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
            water,
            water_fb,
            water_program,
            water_norm: [scale as f32, scale as f32],
            previous,
            previous_fb,
            height_pmv,
            transform,
            floor: elevation.0 as f32,
            programs: HashMap::new(),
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

    /// Forgets the compiled animations, so changed files are read again.
    pub fn reload(&mut self, gl: &glow::Context) {
        for (_, p) in self.programs.drain() {
            if let Ok(p) = p {
                p.delete(gl);
            }
        }
    }

    /// Draws this frame's layer pictures. `find` gives an animation's file by name; `range` is the colour map's
    /// height range, which the heights are measured against. Returns the surface shader's view of them, `None`
    /// when no layer is on, and the errors of animations that did not compile this time.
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
        let active: Vec<&Layer> = layers.iter().filter(|l| l.on && l.opacity > 0.0).take(MAX_LAYERS).collect();
        let mut errors = Vec::new();
        if active.is_empty() {
            self.last_time = None;
            return (None, errors);
        }
        let (w, h) = SIZE;
        let delta = self.last_time.map_or(0.0, |t| (time - t).max(0.0));
        self.last_time = Some(time);
        self.frame += 1;
        unsafe {
            gl.disable(glow::DEPTH_TEST);
            gl.viewport(0, 0, w as i32, h as i32);
            // The sand's height, then as grey for the animations.
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.height_fb.id));
            gl.clear_buffer_f32_slice(glow::COLOR, 0, &[self.floor, 0.0, 0.0, 1.0]);
        }
        terrain.draw_elevation(gl, &self.height_pmv);
        let p = &self.sand_program;
        unsafe { gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.sand_fb)) };
        p.bind(gl);
        p.texture(gl, "heightSampler", 0, glow::TEXTURE_RECTANGLE, self.height);
        p.vec2(gl, "range", [range.0 as f32, range.1 as f32]);
        self.draw_full(gl);
        unsafe { gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.water_fb)) };
        match water {
            Some(g) => {
                let p = &self.water_program;
                p.bind(gl);
                p.texture(gl, "quantitySampler", 0, glow::TEXTURE_RECTANGLE, g.quantity);
                p.texture(gl, "bathymetrySampler", 1, glow::TEXTURE_RECTANGLE, g.bathymetry);
                p.vec2(gl, "waterSize", [g.size.0 as f32, g.size.1 as f32]);
                p.vec2(gl, "outSize", [w as f32, h as f32]);
                p.vec2(gl, "norm", self.water_norm);
                self.draw_full(gl);
            }
            None => unsafe { gl.clear_buffer_f32_slice(glow::COLOR, 0, &[0.0, 0.0, 0.0, 1.0]) },
        }

        let mut params = Vec::new();
        let tex = |v: f64| ((v - range.0) / (range.1 - range.0)) as f32;
        unsafe { gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.fb)) };
        for (i, layer) in active.iter().enumerate() {
            unsafe {
                gl.framebuffer_texture_layer(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, Some(self.array), 0, i as i32);
                gl.clear_buffer_f32_slice(glow::COLOR, 0, &[0.0, 0.0, 0.0, 1.0]);
            }
            let band = layer.heights.map_or([-1.0e9, 1.0e9], |[a, b]| [tex(a), tex(b)]);
            params.push([layer.opacity.clamp(0.0, 1.0), Blend::ALL.iter().position(|b| *b == layer.blend).unwrap_or(0) as f32, band[0], band[1]]);
            let Some(path) = find(&layer.animation) else {
                errors.push(format!("There is no animation called {}.", layer.animation));
                continue;
            };
            let fresh = !self.programs.contains_key(&path);
            let program = self.programs.entry(path.clone()).or_insert_with(|| {
                let source = std::fs::read_to_string(&path).map_err(|e| format!("Cannot read the animation {}: {e}", path.display()))?;
                compile(gl, &layer.animation, &source)
            });
            let p = match program {
                Ok(p) => p,
                // A failed animation stays failed until `reload`, so its error is shown once.
                Err(e) => {
                    if fresh {
                        errors.push(e.clone());
                    }
                    continue;
                }
            };
            p.bind(gl);
            let speed = layer.speed as f64;
            unsafe {
                uniform(gl, p, "iResolution", |l| gl.uniform_3_f32(Some(l), w as f32, h as f32, 1.0));
                uniform(gl, p, "iTime", |l| gl.uniform_1_f32(Some(l), (time * speed) as f32));
                uniform(gl, p, "iTimeDelta", |l| gl.uniform_1_f32(Some(l), (delta * speed) as f32));
                uniform(gl, p, "iFrameRate", |l| gl.uniform_1_f32(Some(l), if delta > 0.0 { (1.0 / delta) as f32 } else { 30.0 }));
                uniform(gl, p, "iFrame", |l| gl.uniform_1_i32(Some(l), self.frame));
                uniform(gl, p, "iMouse", |l| gl.uniform_4_f32(Some(l), w as f32 / 2.0, h as f32 / 2.0, 0.0, 0.0));
                uniform(gl, p, "iDate", |l| gl.uniform_4_f32(Some(l), 0.0, 0.0, 0.0, time as f32));
                uniform(gl, p, "iSampleRate", |l| gl.uniform_1_f32(Some(l), 44100.0));
                uniform(gl, p, "sandboxParams0", |l| gl.uniform_4_f32(Some(l), params[i][0], params[i][1], 0.0, 0.0));
                let res = [256.0, 256.0, 1.0, w as f32, h as f32, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0];
                uniform(gl, p, "iChannelResolution", |l| gl.uniform_3_f32_slice(Some(l), &res));
                for (unit, (name, t)) in [("iChannel0", self.noise), ("iChannel1", self.sand), ("iChannel2", self.water), ("iChannel3", self.previous[i])].into_iter().enumerate() {
                    gl.active_texture(glow::TEXTURE0 + unit as u32);
                    gl.bind_texture(glow::TEXTURE_2D, Some(t));
                    uniform(gl, p, name, |l| gl.uniform_1_i32(Some(l), unit as i32));
                }
            }
            self.draw_full(gl);
            // Kept for the next frame's channel 3.
            unsafe {
                gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(self.previous_fb));
                gl.framebuffer_texture_2d(glow::DRAW_FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(self.previous[i]), 0);
                gl.blit_framebuffer(0, 0, w as i32, h as i32, 0, 0, w as i32, h as i32, glow::COLOR_BUFFER_BIT, glow::NEAREST);
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.fb));
            }
        }
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            gl.active_texture(glow::TEXTURE0);
            gl.enable(glow::DEPTH_TEST);
        }
        (Some(LayerLook { transform: self.transform, texture: self.array, size: [w as f32, h as f32], params }), errors)
    }

    pub fn delete(&mut self, gl: &glow::Context) {
        self.reload(gl);
        self.sand_program.delete(gl);
        self.water_program.delete(gl);
        self.height_fb.delete(gl);
        unsafe {
            gl.delete_framebuffer(self.fb);
            gl.delete_framebuffer(self.sand_fb);
            gl.delete_framebuffer(self.water_fb);
            gl.delete_framebuffer(self.previous_fb);
            for t in &self.previous {
                gl.delete_texture(*t);
            }
            gl.delete_vertex_array(self.vao);
            for t in [self.array, self.noise, self.height, self.sand, self.water] {
                gl.delete_texture(t);
            }
        }
    }
}
