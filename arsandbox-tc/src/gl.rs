// AR Sandbox TC: the small OpenGL base every drawing part uses (shader programs, textures, frame buffers).
// Copyright (C) 2026 the AR Sandbox TC authors. Based on the AR Sandbox (SARndbox) by Oliver Kreylos, UC Davis.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use crate::geom::Mat4;
use glow::HasContext;
use std::collections::HashMap;
use std::path::Path;

pub use glow;

/// The GLSL version line every TC shader starts with: OpenGL 3.3 core is all the baseline features need.
pub const GLSL_VERSION: &str = "#version 330 core\n";
/// The GLSL version line for OpenGL 4.3+ compute shaders.
pub const GLSL_COMPUTE_VERSION: &str = "#version 430 core\n";

/// Returns `(major, minor)` OpenGL context version.
pub fn gl_version(gl: &glow::Context) -> (u32, u32) {
    let v = gl.version();
    (v.major, v.minor)
}

/// Returns true when the current OpenGL context supports GL 4.3+ compute shaders, SSBOs, and at least
/// 16x16 workgroups with >= 16 KB shared memory.
pub fn supports_compute(gl: &glow::Context) -> bool {
    let (maj, min) = gl_version(gl);
    if (maj, min) < (4, 3) {
        return false;
    }
    unsafe {
        let inv = gl.get_parameter_i32(glow::MAX_COMPUTE_WORK_GROUP_INVOCATIONS);
        let shm = gl.get_parameter_i32(glow::MAX_COMPUTE_SHARED_MEMORY_SIZE);
        inv >= 256 && shm >= 16384
    }
}

/// Reads a shader piece from the shader folder.
pub fn shader_source(dir: &Path, name: &str) -> Result<String, String> {
    let path = dir.join(name);
    std::fs::read_to_string(&path).map_err(|e| format!("Cannot read the shader {}: {e}", path.display()))
}

/// A linked shader program whose active uniform locations are cached at link time.
pub struct Program {
    pub id: glow::Program,
    label: String,
    uniforms: HashMap<String, glow::UniformLocation>,
}

impl Program {
    /// Compiles and links one vertex and one fragment shader, each given as pieces put together in order.
    pub fn new(gl: &glow::Context, label: &str, vertex: &[&str], fragment: &[&str]) -> Result<Program, String> {
        unsafe {
            let id = gl.create_program()?;
            let mut shaders = Vec::with_capacity(2);
            for (kind, pieces) in [(glow::VERTEX_SHADER, vertex), (glow::FRAGMENT_SHADER, fragment)] {
                let s = match gl.create_shader(kind) {
                    Ok(s) => s,
                    Err(e) => {
                        for prev in shaders {
                            gl.detach_shader(id, prev);
                            gl.delete_shader(prev);
                        }
                        gl.delete_program(id);
                        return Err(e);
                    }
                };
                gl.shader_source(s, &pieces.concat());
                gl.compile_shader(s);
                if !gl.get_shader_compile_status(s) {
                    let log = gl.get_shader_info_log(s);
                    gl.delete_shader(s);
                    for prev in shaders {
                        gl.detach_shader(id, prev);
                        gl.delete_shader(prev);
                    }
                    gl.delete_program(id);
                    return Err(format!("The {label} shader does not compile: {log}"));
                }
                gl.attach_shader(id, s);
                shaders.push(s);
            }
            gl.bind_attrib_location(id, 0, "position");
            gl.link_program(id);
            for s in shaders {
                gl.detach_shader(id, s);
                gl.delete_shader(s);
            }
            if !gl.get_program_link_status(id) {
                let log = gl.get_program_info_log(id);
                gl.delete_program(id);
                return Err(format!("The {label} shader does not link: {log}"));
            }
            let count = gl.get_active_uniforms(id);
            let mut uniforms = HashMap::with_capacity(count as usize);
            for i in 0..count {
                if let Some(active) = gl.get_active_uniform(id, i) {
                    if let Some(loc) = gl.get_uniform_location(id, &active.name) {
                        if let Some(base) = active.name.strip_suffix("[0]") {
                            if let Some(base_loc) = gl.get_uniform_location(id, base) {
                                uniforms.insert(base.to_string(), base_loc);
                            }
                        }
                        uniforms.insert(active.name, loc);
                    }
                }
            }
            Ok(Program { id, label: label.to_string(), uniforms })
        }
    }

    /// Compiles and links a compute shader program (requires OpenGL 4.3+).
    pub fn compute(gl: &glow::Context, label: &str, source: &[&str]) -> Result<Program, String> {
        unsafe {
            let id = gl.create_program()?;
            let s = match gl.create_shader(glow::COMPUTE_SHADER) {
                Ok(s) => s,
                Err(e) => {
                    gl.delete_program(id);
                    return Err(e);
                }
            };
            gl.shader_source(s, &source.concat());
            gl.compile_shader(s);
            if !gl.get_shader_compile_status(s) {
                let log = gl.get_shader_info_log(s);
                gl.delete_shader(s);
                gl.delete_program(id);
                return Err(format!("The {label} compute shader does not compile: {log}"));
            }
            gl.attach_shader(id, s);
            gl.link_program(id);
            gl.detach_shader(id, s);
            gl.delete_shader(s);
            if !gl.get_program_link_status(id) {
                let log = gl.get_program_info_log(id);
                gl.delete_program(id);
                return Err(format!("The {label} compute shader does not link: {log}"));
            }
            let count = gl.get_active_uniforms(id);
            let mut uniforms = HashMap::with_capacity(count as usize);
            for i in 0..count {
                if let Some(active) = gl.get_active_uniform(id, i) {
                    if let Some(loc) = gl.get_uniform_location(id, &active.name) {
                        if let Some(base) = active.name.strip_suffix("[0]") {
                            if let Some(base_loc) = gl.get_uniform_location(id, base) {
                                uniforms.insert(base.to_string(), base_loc);
                            }
                        }
                        uniforms.insert(active.name, loc);
                    }
                }
            }
            Ok(Program { id, label: label.to_string(), uniforms })
        }
    }

    pub fn bind(&self, gl: &glow::Context) {
        unsafe { gl.use_program(Some(self.id)) }
    }

    /// Returns the cached location of an active uniform, or `None` if unused/absent.
    pub fn uniform_location(&self, name: &str) -> Option<&glow::UniformLocation> {
        self.uniforms.get(name)
    }

    fn loc(&self, name: &str) -> Option<&glow::UniformLocation> {
        let loc = self.uniforms.get(name);
        debug_assert!(loc.is_some(), "the {} shader has no uniform {name}", self.label);
        loc
    }

    pub fn int(&self, gl: &glow::Context, name: &str, v: i32) {
        unsafe { gl.uniform_1_i32(self.loc(name), v) }
    }
    pub fn float(&self, gl: &glow::Context, name: &str, v: f32) {
        unsafe { gl.uniform_1_f32(self.loc(name), v) }
    }
    pub fn vec2(&self, gl: &glow::Context, name: &str, v: [f32; 2]) {
        unsafe { gl.uniform_2_f32_slice(self.loc(name), &v) }
    }
    pub fn vec3(&self, gl: &glow::Context, name: &str, v: [f32; 3]) {
        unsafe { gl.uniform_3_f32_slice(self.loc(name), &v) }
    }
    pub fn vec4(&self, gl: &glow::Context, name: &str, v: [f32; 4]) {
        unsafe { gl.uniform_4_f32_slice(self.loc(name), &v) }
    }
    pub fn vec4s(&self, gl: &glow::Context, name: &str, v: &[[f32; 4]]) {
        unsafe { gl.uniform_4_f32_slice(self.loc(name), v.as_flattened()) }
    }
    /// Uploads a row-major double matrix as the C++ program does: each entry rounded to float.
    pub fn mat4(&self, gl: &glow::Context, name: &str, m: &Mat4) {
        unsafe { gl.uniform_matrix_4_f32_slice(self.loc(name), false, &column_major(m)) }
    }
    /// Binds a texture to a texture unit and points a sampler uniform at it.
    pub fn texture(&self, gl: &glow::Context, name: &str, unit: u32, target: u32, tex: glow::Texture) {
        unsafe {
            gl.active_texture(glow::TEXTURE0 + unit);
            gl.bind_texture(target, Some(tex));
        }
        self.int(gl, name, unit as i32);
    }

    pub fn delete(&self, gl: &glow::Context) {
        unsafe { gl.delete_program(self.id) }
    }
}

/// A row-major double matrix as column-major floats, the order OpenGL takes.
pub fn column_major(m: &Mat4) -> [f32; 16] {
    let mut out = [0.0f32; 16];
    for j in 0..4 {
        for i in 0..4 {
            out[j * 4 + i] = m[i][j] as f32;
        }
    }
    out
}

/// Creates a rectangle texture with nearest sampling and edge clamping, optionally filled.
/// On OpenGL 4.2+, allocates immutable storage via `glTexStorage2D` so compute shaders can bind it via
/// `glBindImageTexture` (`image2DRect`) cleanly on all drivers.
pub fn rect_texture(gl: &glow::Context, internal: u32, w: usize, h: usize, format: u32, ty: u32, data: Option<&[u8]>) -> Result<glow::Texture, String> {
    let immutable = gl_version(gl) >= (4, 2);
    unsafe {
        let t = gl.create_texture()?;
        gl.bind_texture(glow::TEXTURE_RECTANGLE, Some(t));
        for (p, v) in [
            (glow::TEXTURE_MIN_FILTER, glow::NEAREST),
            (glow::TEXTURE_MAG_FILTER, glow::NEAREST),
            (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
            (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
        ] {
            gl.tex_parameter_i32(glow::TEXTURE_RECTANGLE, p, v as i32);
        }
        if immutable {
            gl.tex_storage_2d(glow::TEXTURE_RECTANGLE, 1, internal, w as i32, h as i32);
            if let Some(bytes) = data {
                gl.tex_sub_image_2d(glow::TEXTURE_RECTANGLE, 0, 0, 0, w as i32, h as i32, format, ty, glow::PixelUnpackData::Slice(Some(bytes)));
            }
        } else {
            gl.tex_image_2d(glow::TEXTURE_RECTANGLE, 0, internal as i32, w as i32, h as i32, 0, format, ty, glow::PixelUnpackData::Slice(data));
        }
        gl.bind_texture(glow::TEXTURE_RECTANGLE, None);
        Ok(t)
    }
}

/// Non-blocking ring of `GL_TIME_ELAPSED` GPU timer queries (3-frame ring avoids stalls).
pub struct GpuTimer {
    queries: [glow::Query; 3],
    in_flight: [bool; 3],
    write: usize,
    last_ns: u64,
}

impl GpuTimer {
    pub fn new(gl: &glow::Context) -> Result<Self, String> {
        unsafe {
            let q0 = gl.create_query()?;
            let q1 = match gl.create_query() {
                Ok(q) => q,
                Err(e) => {
                    gl.delete_query(q0);
                    return Err(e);
                }
            };
            let q2 = match gl.create_query() {
                Ok(q) => q,
                Err(e) => {
                    gl.delete_query(q0);
                    gl.delete_query(q1);
                    return Err(e);
                }
            };
            Ok(GpuTimer { queries: [q0, q1, q2], in_flight: [false; 3], write: 0, last_ns: 0 })
        }
    }

    pub fn begin(&mut self, gl: &glow::Context) {
        let slot = self.write;
        if self.in_flight[slot] {
            unsafe {
                if gl.get_query_parameter_u32(self.queries[slot], glow::QUERY_RESULT_AVAILABLE) != 0 {
                    self.last_ns = gl.get_query_parameter_u64(self.queries[slot], glow::QUERY_RESULT);
                    self.in_flight[slot] = false;
                }
            }
        }
        if !self.in_flight[slot] {
            unsafe { gl.begin_query(glow::TIME_ELAPSED, self.queries[slot]) };
        }
    }

    pub fn end(&mut self, gl: &glow::Context) {
        let slot = self.write;
        if !self.in_flight[slot] {
            unsafe { gl.end_query(glow::TIME_ELAPSED) };
            self.in_flight[slot] = true;
        }
        self.write = (slot + 1) % 3;
    }

    /// Most recently completed GPU duration in milliseconds (non-blocking; may lag 1-2 frames).
    pub fn last_ms(&mut self, gl: &glow::Context) -> f64 {
        // Harvest any ready oldest slot without blocking.
        for offset in 0..3 {
            let idx = (self.write + offset) % 3;
            if self.in_flight[idx] {
                unsafe {
                    if gl.get_query_parameter_u32(self.queries[idx], glow::QUERY_RESULT_AVAILABLE) != 0 {
                        self.last_ns = gl.get_query_parameter_u64(self.queries[idx], glow::QUERY_RESULT);
                        self.in_flight[idx] = false;
                    }
                }
            }
        }
        self.last_ns as f64 * 1.0e-6
    }

    pub fn delete(&self, gl: &glow::Context) {
        unsafe {
            for q in self.queries {
                gl.delete_query(q);
            }
        }
    }
}

/// Sets nearest or linear sampling on a rectangle texture.
pub fn set_linear(gl: &glow::Context, tex: glow::Texture, linear: bool) {
    let f = if linear { glow::LINEAR } else { glow::NEAREST } as i32;
    unsafe {
        gl.bind_texture(glow::TEXTURE_RECTANGLE, Some(tex));
        gl.tex_parameter_i32(glow::TEXTURE_RECTANGLE, glow::TEXTURE_MIN_FILTER, f);
        gl.tex_parameter_i32(glow::TEXTURE_RECTANGLE, glow::TEXTURE_MAG_FILTER, f);
    }
}

/// Uploads a float image into a one-channel rectangle texture.
pub fn upload_red(gl: &glow::Context, tex: glow::Texture, w: usize, h: usize, values: &[f32]) {
    unsafe {
        gl.bind_texture(glow::TEXTURE_RECTANGLE, Some(tex));
        gl.tex_sub_image_2d(glow::TEXTURE_RECTANGLE, 0, 0, 0, w as i32, h as i32, glow::RED, glow::FLOAT, glow::PixelUnpackData::Slice(Some(bytes_of(values))));
        gl.bind_texture(glow::TEXTURE_RECTANGLE, None);
    }
}

pub fn bytes_of(values: &[f32]) -> &[u8] {
    // SAFETY: f32 has no invalid bit patterns and u8 has alignment 1.
    unsafe { std::slice::from_raw_parts(values.as_ptr().cast(), std::mem::size_of_val(values)) }
}

/// A frame buffer drawing into the given rectangle textures, with an optional depth buffer.
pub struct Framebuffer {
    pub id: glow::Framebuffer,
    depth: Option<glow::Renderbuffer>,
}

impl Framebuffer {
    pub fn new(gl: &glow::Context, colors: &[glow::Texture], depth_size: Option<(usize, usize)>) -> Result<Framebuffer, String> {
        unsafe {
            let id = gl.create_framebuffer()?;
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(id));
            let mut bufs = Vec::new();
            for (i, t) in colors.iter().enumerate() {
                let a = glow::COLOR_ATTACHMENT0 + i as u32;
                gl.framebuffer_texture_2d(glow::FRAMEBUFFER, a, glow::TEXTURE_RECTANGLE, Some(*t), 0);
                bufs.push(a);
            }
            gl.draw_buffers(&bufs);
            let depth = match depth_size {
                Some((w, h)) => {
                    let r = match gl.create_renderbuffer() {
                        Ok(r) => r,
                        Err(e) => {
                            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
                            gl.delete_framebuffer(id);
                            return Err(e);
                        }
                    };
                    gl.bind_renderbuffer(glow::RENDERBUFFER, Some(r));
                    gl.renderbuffer_storage(glow::RENDERBUFFER, glow::DEPTH_COMPONENT24, w as i32, h as i32);
                    gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, glow::DEPTH_ATTACHMENT, glow::RENDERBUFFER, Some(r));
                    Some(r)
                }
                None => None,
            };
            let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            if status != glow::FRAMEBUFFER_COMPLETE {
                gl.delete_framebuffer(id);
                if let Some(r) = depth {
                    gl.delete_renderbuffer(r);
                }
                return Err(format!("The graphics driver cannot draw into a float picture (frame buffer status {status:#x})."));
            }
            Ok(Framebuffer { id, depth })
        }
    }

    pub fn delete(&self, gl: &glow::Context) {
        unsafe {
            gl.delete_framebuffer(self.id);
            if let Some(r) = self.depth {
                gl.delete_renderbuffer(r);
            }
        }
    }
}

/// Reads one channel of a rectangle texture as floats, row by row from the bottom.
pub fn read_texture(gl: &glow::Context, tex: glow::Texture, w: usize, h: usize, format: u32, channels: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; w * h * channels];
    unsafe {
        let fb = gl.create_framebuffer().expect("frame buffer");
        gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(fb));
        gl.framebuffer_texture_2d(glow::READ_FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_RECTANGLE, Some(tex), 0);
        gl.read_buffer(glow::COLOR_ATTACHMENT0);
        gl.pixel_store_i32(glow::PACK_ALIGNMENT, 1);
        let bytes = std::slice::from_raw_parts_mut(out.as_mut_ptr().cast::<u8>(), out.len() * 4);
        gl.read_pixels(0, 0, w as i32, h as i32, format, glow::FLOAT, glow::PixelPackData::Slice(Some(bytes)));
        gl.bind_framebuffer(glow::READ_FRAMEBUFFER, None);
        gl.delete_framebuffer(fb);
    }
    out
}

/// Reads the window's drawn picture as RGB bytes, top row first.
pub fn read_window_rgb(gl: &glow::Context, w: usize, h: usize) -> Vec<u8> {
    let mut px = vec![0u8; w * h * 3];
    unsafe {
        gl.bind_framebuffer(glow::READ_FRAMEBUFFER, None);
        gl.read_buffer(glow::BACK);
        gl.pixel_store_i32(glow::PACK_ALIGNMENT, 1);
        gl.read_pixels(0, 0, w as i32, h as i32, glow::RGB, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut px)));
    }
    let row = w * 3;
    if h > 1 && row > 0 {
        let half = h / 2;
        let mid = px.len() - half * row;
        let (top, bottom) = px.split_at_mut(mid);
        for (a, b) in top.chunks_exact_mut(row).take(half).zip(bottom.chunks_exact_mut(row).rev()) {
            a.swap_with_slice(b);
        }
    }
    px
}

/// A vertex array with one float vec2 attribute at location 0 and an optional index buffer.
pub struct Mesh {
    pub vao: glow::VertexArray,
    vbo: glow::Buffer,
    ibo: Option<glow::Buffer>,
}

impl Mesh {
    pub fn new(gl: &glow::Context, positions: &[f32], indices: Option<&[u32]>) -> Result<Mesh, String> {
        unsafe {
            let vao = gl.create_vertex_array()?;
            gl.bind_vertex_array(Some(vao));
            let vbo = match gl.create_buffer() {
                Ok(b) => b,
                Err(e) => {
                    gl.bind_vertex_array(None);
                    gl.delete_vertex_array(vao);
                    return Err(e);
                }
            };
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes_of(positions), glow::STATIC_DRAW);
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 8, 0);
            let ibo = match indices {
                Some(ix) => {
                    let b = match gl.create_buffer() {
                        Ok(b) => b,
                        Err(e) => {
                            gl.bind_vertex_array(None);
                            gl.delete_buffer(vbo);
                            gl.delete_vertex_array(vao);
                            return Err(e);
                        }
                    };
                    gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(b));
                    let bytes = std::slice::from_raw_parts(ix.as_ptr().cast::<u8>(), ix.len() * 4);
                    gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, bytes, glow::STATIC_DRAW);
                    Some(b)
                }
                None => None,
            };
            gl.bind_vertex_array(None);
            Ok(Mesh { vao, vbo, ibo })
        }
    }

    pub fn delete(&self, gl: &glow::Context) {
        unsafe {
            gl.delete_vertex_array(self.vao);
            gl.delete_buffer(self.vbo);
            if let Some(b) = self.ibo {
                gl.delete_buffer(b);
            }
        }
    }
}
