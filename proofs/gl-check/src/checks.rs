// AR Sandbox TC: gl-check proof, one function per check.
// Copyright (C) 2026 the AR Sandbox TC authors.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

//! Each check returns `Ok(detail)` for PASS and `Err(detail)` for FAIL. All need a current context.

use glow::{Context, HasContext, PixelPackData, PixelUnpackData};

/// `glPrimitiveRestartIndex`, which glow does not wrap; `None` when the driver does not export it.
pub type RestartIndexFn = Option<unsafe extern "system" fn(u32)>;

type Outcome = Result<String, String>;

const RECT: u32 = glow::TEXTURE_RECTANGLE;
const ATT0: u32 = glow::COLOR_ATTACHMENT0;
const A: [f32; 4] = [-1.5, 0.25, 3.0e6, 1.0];
const B: [f32; 4] = [1.0e-6, -2.0, 0.5, 7.0];
const GRID_W: u32 = 640;
const GRID_H: u32 = 480;

// Full-window quad from gl_VertexID, drawn as a 4-vertex strip without vertex buffers.
const QUAD_VS: &str = "void main() {
    gl_Position = vec4(vec2(gl_VertexID & 1, gl_VertexID >> 1) * 2.0 - 1.0, 0.0, 1.0); }";
// Vertex i of the grid sits on pixel corner (i % 640, i / 640) of the 639 by 479 target.
const GRID_VS: &str = "void main() { vec2 p = vec2(gl_VertexID % 640, gl_VertexID / 640) / vec2(639.0, 479.0);
    gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0); }";

unsafe fn bytes<T>(v: &[T]) -> &[u8] {
    std::slice::from_raw_parts(v.as_ptr().cast(), std::mem::size_of_val(v))
}

fn same_bits(got: &[f32], want: &[f32]) -> bool {
    got.len() == want.len() && got.iter().zip(want).all(|(g, w)| g.to_bits() == w.to_bits())
}

/// Compiles and links `vs` and `fs` under `#version <version> core`, makes the program current, binds a fresh VAO.
unsafe fn program(gl: &Context, version: u32, vs: &str, fs: &str) -> Result<glow::Program, String> {
    let p = gl.create_program()?;
    for (kind, body) in [(glow::VERTEX_SHADER, vs), (glow::FRAGMENT_SHADER, fs)] {
        let s = gl.create_shader(kind)?;
        gl.shader_source(s, &format!("#version {version} core\n{body}\n"));
        gl.compile_shader(s);
        if !gl.get_shader_compile_status(s) {
            return Err(format!("GLSL {version} compile: {}", gl.get_shader_info_log(s).trim()));
        }
        gl.attach_shader(p, s);
    }
    gl.link_program(p);
    if !gl.get_program_link_status(p) {
        return Err(format!("GLSL {version} link: {}", gl.get_program_info_log(p).trim()));
    }
    gl.use_program(Some(p));
    gl.bind_vertex_array(Some(gl.create_vertex_array()?));
    Ok(p)
}

/// A rectangle texture, nearest filtering, left bound to `TEXTURE_RECTANGLE` on the active unit.
unsafe fn rect_texture(gl: &Context, internal: u32, w: i32, h: i32, data: Option<&[f32]>)
    -> Result<glow::Texture, String> {
    let t = gl.create_texture()?;
    gl.bind_texture(RECT, Some(t));
    gl.tex_parameter_i32(RECT, glow::TEXTURE_MIN_FILTER, glow::NEAREST as i32);
    gl.tex_parameter_i32(RECT, glow::TEXTURE_MAG_FILTER, glow::NEAREST as i32);
    let format = if internal == glow::R32F { glow::RED } else { glow::RGBA };
    let data = PixelUnpackData::Slice(data.map(|d| bytes(d)));
    gl.tex_image_2d(RECT, 0, internal as i32, w, h, 0, format, glow::FLOAT, data);
    Ok(t)
}

/// A bound framebuffer with `n` rectangle-texture colour attachments, all drawn to; the viewport covers it.
unsafe fn target(gl: &Context, internal: u32, w: i32, h: i32, n: u32) -> Result<(), String> {
    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(gl.create_framebuffer()?));
    let attachments: Vec<u32> = (ATT0..ATT0 + n).collect();
    for &a in &attachments {
        gl.framebuffer_texture_2d(glow::FRAMEBUFFER, a, RECT, Some(rect_texture(gl, internal, w, h, None)?), 0);
    }
    gl.draw_buffers(&attachments);
    gl.viewport(0, 0, w, h);
    match gl.check_framebuffer_status(glow::FRAMEBUFFER) {
        glow::FRAMEBUFFER_COMPLETE => Ok(()),
        s => Err(format!("framebuffer incomplete, status 0x{s:x}")),
    }
}

/// `glReadPixels(0, 0, w, h, format, GL_FLOAT)` from attachment `a` of the bound framebuffer.
unsafe fn read(gl: &Context, a: u32, w: i32, h: i32, format: u32) -> Vec<f32> {
    let channels = if format == glow::RED { 1 } else { 4 };
    let mut buf = vec![0u8; (w * h * channels * 4) as usize];
    gl.read_buffer(a);
    gl.read_pixels(0, 0, w, h, format, glow::FLOAT, PixelPackData::Slice(Some(&mut buf)));
    buf.chunks_exact(4).map(|b| f32::from_ne_bytes(b.try_into().unwrap())).collect()
}

pub unsafe fn mrt_rgba32f_rect(gl: &Context) -> Outcome {
    target(gl, glow::RGBA32F, 4, 4, 2)?;
    Ok("2 GL_RGBA32F rectangle attachments, complete".into())
}

pub unsafe fn float_roundtrip(gl: &Context) -> Outcome {
    target(gl, glow::RGBA32F, 4, 4, 2)?;
    // Uniforms, not GLSL literals, so the values reach the shader bit for bit.
    let p = program(gl, 330, QUAD_VS, "uniform vec4 a, b;
        layout(location = 0) out vec4 o0; layout(location = 1) out vec4 o1;
        void main() { o0 = a; o1 = b; }")?;
    gl.uniform_4_f32_slice(gl.get_uniform_location(p, "a").as_ref(), &A);
    gl.uniform_4_f32_slice(gl.get_uniform_location(p, "b").as_ref(), &B);
    gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
    for (i, want) in [A, B].iter().enumerate() {
        let got = read(gl, ATT0 + i as u32, 4, 4, glow::RGBA);
        if let Some(px) = got.chunks_exact(4).find(|px| !same_bits(px, want)) {
            return Err(format!("attachment {i}: read {px:?}, wrote {want:?}"));
        }
    }
    Ok(format!("{A:?} and {B:?} read back bit for bit"))
}

/// `rect_sampler_330` and `rect_sampler_450`: the shader differs only in its `#version` line.
pub unsafe fn rect_sampler(gl: &Context, version: u32) -> Outcome {
    let want: Vec<f32> = (0..16).map(|i| -100.0 + i as f32 * 3.7).collect();
    target(gl, glow::RGBA32F, 4, 4, 1)?;
    // Created after the target so it stays bound on unit 0, where the sampler uniform points by default.
    rect_texture(gl, glow::R32F, 4, 4, Some(&want))?;
    program(gl, version, QUAD_VS, "uniform sampler2DRect t; out vec4 o;
        void main() { o = vec4(texture(t, gl_FragCoord.xy).r); }")?;
    gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
    let got: Vec<f32> = read(gl, ATT0, 4, 4, glow::RGBA).into_iter().step_by(4).collect();
    if same_bits(&got, &want) {
        Ok("16 distinct GL_R32F texels read back exactly".into())
    } else {
        Err(format!("read {got:?}, wanted {want:?}"))
    }
}

pub unsafe fn r32f_readback_1px(gl: &Context) -> Outcome {
    let want = -87.6543f32;
    target(gl, glow::R32F, 4, 4, 1)?;
    let p = program(gl, 330, QUAD_VS, "uniform float v; out float o; void main() { o = v; }")?;
    gl.uniform_1_f32(gl.get_uniform_location(p, "v").as_ref(), want);
    gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
    let got = read(gl, ATT0, 1, 1, glow::RED)[0];
    if got.to_bits() == want.to_bits() { Ok(format!("{got}")) } else { Err(format!("read {got}, wrote {want}")) }
}

/// Sets up the grid draw into a cleared 639 by 479 `GL_R32F` target with additive blending; returns the index count.
unsafe fn grid(gl: &Context, restart: RestartIndexFn) -> Result<i32, String> {
    let restart = restart.ok_or("glPrimitiveRestartIndex not found")?;
    target(gl, glow::R32F, GRID_W as i32 - 1, GRID_H as i32 - 1, 1)?;
    program(gl, 330, GRID_VS, "out float o; void main() { o = 1.0; }")?;
    let mut indices = Vec::new();
    for y in 0..GRID_H - 1 {
        for x in 0..GRID_W {
            indices.extend([y * GRID_W + x, (y + 1) * GRID_W + x]);
        }
        indices.push(u32::MAX);
    }
    gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(gl.create_buffer()?));
    gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, bytes(&indices), glow::STATIC_DRAW);
    gl.enable(glow::PRIMITIVE_RESTART);
    restart(u32::MAX);
    gl.enable(glow::BLEND);
    gl.blend_func(glow::ONE, glow::ONE);
    gl.clear_color(0.0, 0.0, 0.0, 0.0);
    gl.clear(glow::COLOR_BUFFER_BIT);
    Ok(indices.len() as i32)
}

pub unsafe fn grid_strip(gl: &Context, restart: RestartIndexFn) -> Outcome {
    let count = grid(gl, restart)?;
    gl.draw_elements(glow::TRIANGLE_STRIP, count, glow::UNSIGNED_INT, 0);
    let (w, h) = (GRID_W as i32 - 1, GRID_H as i32 - 1);
    let px = read(gl, ATT0, w, h, glow::RED);
    gl.disable(glow::BLEND);
    let bad = px.iter().filter(|&&v| v != 1.0).count();
    match px.iter().position(|&v| v != 1.0) {
        None => Ok(format!("{} pixels, each covered once", px.len())),
        Some(i) => {
            let (x, y, v) = (i as i32 % w, i as i32 / w, px[i]);
            Err(format!("{bad} of {} pixels not 1.0, first at x={x} y={y}: {v}", px.len()))
        }
    }
}

pub unsafe fn timer_query(gl: &Context, restart: RestartIndexFn) -> Outcome {
    let count = grid(gl, restart)?;
    let q = gl.create_query()?;
    gl.begin_query(glow::TIME_ELAPSED, q);
    gl.draw_elements(glow::TRIANGLE_STRIP, count, glow::UNSIGNED_INT, 0);
    gl.end_query(glow::TIME_ELAPSED);
    let ns = gl.get_query_parameter_u64(q, glow::QUERY_RESULT);
    gl.disable(glow::BLEND);
    if ns > 0 { Ok(format!("grid draw {ns} ns")) } else { Err("GL_TIME_ELAPSED returned 0".into()) }
}
