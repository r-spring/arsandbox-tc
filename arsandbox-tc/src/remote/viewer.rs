// AR Sandbox TC: standalone interactive OpenGL 3.3 3D viewer for remote sandbox streaming (`--client`).
// Copyright (C) 2026 the AR Sandbox TC authors. Based on SandboxClient.cpp of the AR Sandbox (Oliver Kreylos,
// GPL 2 or later).
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use super::client::RemoteClient;
use super::{GridSnapshot, LookState, ViewerPose};
use crate::colormap::ColorMap;
use crate::geom::{self, Mat4, Vec3};
use crate::gl::{self, glow, Program};
use crate::picture::Picture;
use crate::terrain::grid_indices;
use glow::HasContext;
use glutin::config::ConfigTemplateBuilder;
use glutin::context::{ContextApi, ContextAttributesBuilder, GlProfile, NotCurrentGlContext, PossiblyCurrentContext, PossiblyCurrentGlContext, Version};
use glutin::display::{GetGlDisplay, GlDisplay};
use glutin::surface::{GlSurface, Surface, SurfaceAttributesBuilder, SwapInterval, WindowSurface};
use glutin_winit::{DisplayBuilder, GlWindow};
use raw_window_handle::HasWindowHandle;
use std::collections::HashSet;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Window, WindowId};

/// Options for `arsandbox-tc --client <host[:port]>`.
#[derive(Clone, Debug)]
pub struct ViewerOptions {
    pub target: String,
    pub shaders: PathBuf,
    pub color_map: Option<PathBuf>,
    pub window: Option<(u32, u32)>,
    pub frames: Option<u64>,
    pub screenshots: Vec<(u64, PathBuf)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CameraMode {
    Orbit,
    Fly,
}

struct Camera {
    mode: CameraMode,
    /// Orbit target (grid coordinates, cm).
    target: Vec3,
    yaw: f64,
    pitch: f64,
    distance: f64,
    /// Fly eye position (grid coordinates, cm).
    fly_pos: Vec3,
    fly_yaw: f64,
    fly_pitch: f64,
    fov_y_rad: f64,
}

impl Default for Camera {
    fn default() -> Self {
        Camera {
            mode: CameraMode::Orbit,
            target: [50.0, 37.5, 0.0],
            yaw: -0.65,
            pitch: 0.72,
            distance: 135.0,
            fly_pos: [50.0, -35.0, 65.0],
            fly_yaw: std::f64::consts::FRAC_PI_2,
            fly_pitch: -0.58,
            fov_y_rad: 45.0f64.to_radians(),
        }
    }
}

impl Camera {
    fn reset_for(&mut self, snap: &GridSnapshot) {
        let ext = snap.grid_extent();
        let mid_x = ext[0] as f64 * 0.5;
        let mid_y = ext[1] as f64 * 0.5;
        let mid_z = snap.calc_bathymetry(ext[0] * 0.5, ext[1] * 0.5) as f64;
        let diag = (ext[0] as f64).hypot(ext[1] as f64).max(10.0);
        self.target = [mid_x, mid_y, mid_z];
        self.yaw = -0.62;
        self.pitch = 0.66;
        self.distance = diag * 1.26;
        self.fly_pos = [mid_x, mid_y - diag * 0.78, mid_z + diag * 0.62];
        self.fly_yaw = std::f64::consts::FRAC_PI_2;
        self.fly_pitch = -0.55;
    }

    fn eye_and_dir(&self) -> (Vec3, Vec3) {
        match self.mode {
            CameraMode::Orbit => {
                let cp = self.pitch.cos();
                let eye = [
                    self.target[0] + self.distance * cp * self.yaw.sin(),
                    self.target[1] - self.distance * cp * self.yaw.cos(),
                    self.target[2] + self.distance * self.pitch.sin(),
                ];
                let d = geom::sub(self.target, eye);
                let len = geom::mag(d).max(1e-6);
                (eye, geom::scale(d, 1.0 / len))
            }
            CameraMode::Fly => {
                let cp = self.fly_pitch.cos();
                let dir = [cp * self.fly_yaw.cos(), cp * self.fly_yaw.sin(), self.fly_pitch.sin()];
                (self.fly_pos, dir)
            }
        }
    }

    fn view_matrix(&self) -> Mat4 {
        let (eye, dir) = self.eye_and_dir();
        let center = geom::add(eye, dir);
        look_at(eye, center, [0.0, 0.0, 1.0])
    }

    fn proj_matrix(&self, aspect: f64, extent: [f32; 2]) -> Mat4 {
        let diag = (extent[0] as f64).hypot(extent[1] as f64).max(20.0);
        let near = (diag * 0.005).clamp(0.1, 2.0);
        let far = (diag * 12.0).max(self.distance * 3.0 + diag * 2.0);
        perspective(self.fov_y_rad, aspect.max(0.1), near, far)
    }

    fn screen_ray(&self, px: f64, py: f64, viewport: (usize, usize), extent: [f32; 2]) -> Option<(Vec3, Vec3)> {
        let (w, h) = (viewport.0 as f64, viewport.1 as f64);
        if w <= 0.0 || h <= 0.0 {
            return None;
        }
        let vp = geom::mul(&self.proj_matrix(w / h, extent), &self.view_matrix());
        let inv = geom::invert(&vp)?;
        let nx = 2.0 * px / w - 1.0;
        let ny = 1.0 - 2.0 * py / h;
        let p0 = geom::transform_point(&inv, [nx, ny, -1.0]);
        let p1 = geom::transform_point(&inv, [nx, ny, 1.0]);
        Some((p0, p1))
    }

    fn set_mode(&mut self, next: CameraMode) {
        if self.mode == next {
            return;
        }
        let (eye, dir) = self.eye_and_dir();
        match next {
            CameraMode::Fly => {
                self.fly_pos = eye;
                self.fly_yaw = dir[1].atan2(dir[0]);
                self.fly_pitch = dir[2].clamp(-0.999, 0.999).asin();
            }
            CameraMode::Orbit => {
                self.target = geom::add(eye, geom::scale(dir, self.distance));
                let back = geom::sub(eye, self.target);
                let len = geom::mag(back).max(1.0);
                self.distance = len;
                self.pitch = (back[2] / len).clamp(-0.98, 0.98).asin();
                self.yaw = back[0].atan2(-back[1]);
            }
        }
        self.mode = next;
    }

    fn step_fly(&mut self, keys: &HashSet<String>, dt: f64, extent: [f32; 2]) {
        if self.mode != CameraMode::Fly || keys.is_empty() {
            return;
        }
        let base_speed = (extent[0] as f64).hypot(extent[1] as f64).max(40.0) * 0.45;
        let sprint = if keys.contains("Shift") { 2.6 } else { 1.0 };
        let step = base_speed * sprint * dt;
        let (_, forward) = self.eye_and_dir();
        let right_raw = geom::cross(forward, [0.0, 0.0, 1.0]);
        let rl = geom::mag(right_raw).max(1e-6);
        let right = geom::scale(right_raw, 1.0 / rl);
        let mut delta = [0.0; 3];
        if keys.contains("w") || keys.contains("ArrowUp") {
            delta = geom::add(delta, geom::scale(forward, step));
        }
        if keys.contains("s") || keys.contains("ArrowDown") {
            delta = geom::add(delta, geom::scale(forward, -step));
        }
        if keys.contains("d") || keys.contains("ArrowRight") {
            delta = geom::add(delta, geom::scale(right, step));
        }
        if keys.contains("a") || keys.contains("ArrowLeft") {
            delta = geom::add(delta, geom::scale(right, -step));
        }
        if keys.contains("e") || keys.contains("Space") {
            delta[2] += step;
        }
        if keys.contains("q") {
            delta[2] -= step;
        }
        self.fly_pos = geom::add(self.fly_pos, delta);
    }
}

fn look_at(eye: Vec3, center: Vec3, up: Vec3) -> Mat4 {
    let f_raw = geom::sub(center, eye);
    let fl = geom::mag(f_raw).max(1e-9);
    let f = geom::scale(f_raw, 1.0 / fl);
    let s_raw = geom::cross(f, up);
    let sl = geom::mag(s_raw).max(1e-9);
    let s = geom::scale(s_raw, 1.0 / sl);
    let u = geom::cross(s, f);
    [
        [s[0], s[1], s[2], -geom::dot(s, eye)],
        [u[0], u[1], u[2], -geom::dot(u, eye)],
        [-f[0], -f[1], -f[2], geom::dot(f, eye)],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

fn perspective(fov_y_rad: f64, aspect: f64, near: f64, far: f64) -> Mat4 {
    let f = 1.0 / (fov_y_rad * 0.5).tan();
    let nf = 1.0 / (near - far);
    [
        [f / aspect, 0.0, 0.0, 0.0],
        [0.0, f, 0.0, 0.0],
        [0.0, 0.0, (far + near) * nf, 2.0 * far * near * nf],
        [0.0, 0.0, -1.0, 0.0],
    ]
}

fn screen_from_clip(vw: f64, vh: f64) -> Mat4 {
    [
        [vw * 0.5, 0.0, 0.0, vw * 0.5],
        [0.0, vh * 0.5, 0.0, vh * 0.5],
        [0.0, 0.0, 0.5, 0.5],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

/// Builds a model matrix transforming local `(0,0,0)` avatar pointing along `-Z` to `pos` pointing along `dir`.
fn avatar_model_matrix(pos: Vec3, dir: Vec3, scale: f64) -> Mat4 {
    let dl = geom::mag(dir);
    let fwd = if dl > 1e-6 { geom::scale(dir, 1.0 / dl) } else { [0.0, 0.0, -1.0] };
    let up_ref = if fwd[2].abs() > 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 0.0, 1.0] };
    let right_raw = geom::cross(fwd, up_ref);
    let right = geom::scale(right_raw, 1.0 / geom::mag(right_raw).max(1e-6));
    let up = geom::cross(right, fwd);
    [
        [right[0] * scale, up[0] * scale, -fwd[0] * scale, pos[0]],
        [right[1] * scale, up[1] * scale, -fwd[1] * scale, pos[1]],
        [right[2] * scale, up[2] * scale, -fwd[2] * scale, pos[2]],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

struct Mesh3D {
    vao: glow::VertexArray,
    vbo: glow::Buffer,
    count: i32,
}

impl Mesh3D {
    fn from_interleaved(gl: &glow::Context, data: &[f32]) -> Result<Self, String> {
        unsafe {
            let vao = gl.create_vertex_array()?;
            let vbo = gl.create_buffer()?;
            gl.bind_vertex_array(Some(vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, gl::bytes_of(data), glow::DYNAMIC_DRAW);
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, 24, 0);
            gl.enable_vertex_attrib_array(1);
            gl.vertex_attrib_pointer_f32(1, 3, glow::FLOAT, false, 24, 12);
            gl.bind_vertex_array(None);
            Ok(Mesh3D { vao, vbo, count: (data.len() / 6) as i32 })
        }
    }

    fn update(&mut self, gl: &glow::Context, data: &[f32]) {
        unsafe {
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, gl::bytes_of(data), glow::DYNAMIC_DRAW);
        }
        self.count = (data.len() / 6) as i32;
    }

    fn draw(&self, gl: &glow::Context) {
        if self.count <= 0 {
            return;
        }
        unsafe {
            gl.bind_vertex_array(Some(self.vao));
            gl.draw_arrays(glow::TRIANGLES, 0, self.count);
            gl.bind_vertex_array(None);
        }
    }

    fn delete(&self, gl: &glow::Context) {
        unsafe {
            gl.delete_vertex_array(self.vao);
            gl.delete_buffer(self.vbo);
        }
    }
}

/// Builds a simple sphere + direction cone pointing along `-Z` for remote viewer avatars.
fn build_avatar_geometry() -> Vec<f32> {
    let mut out = Vec::new();
    let mut push = |p: [f32; 3], n: [f32; 3]| out.extend_from_slice(&[p[0], p[1], p[2], n[0], n[1], n[2]]);
    let segs = 12usize;
    let rings = 6usize;
    let r = 0.8f32;
    for ri in 0..rings {
        let t0 = std::f32::consts::PI * ri as f32 / rings as f32;
        let t1 = std::f32::consts::PI * (ri + 1) as f32 / rings as f32;
        for si in 0..segs {
            let p0 = std::f32::consts::TAU * si as f32 / segs as f32;
            let p1 = std::f32::consts::TAU * (si + 1) as f32 / segs as f32;
            let pt = |t: f32, p: f32| {
                let n = [t.sin() * p.cos(), t.sin() * p.sin(), t.cos()];
                ([n[0] * r, n[1] * r, n[2] * r], n)
            };
            let (a, na) = pt(t0, p0);
            let (b, nb) = pt(t1, p0);
            let (c, nc) = pt(t1, p1);
            let (d, nd) = pt(t0, p1);
            push(a, na);
            push(b, nb);
            push(c, nc);
            push(a, na);
            push(c, nc);
            push(d, nd);
        }
    }
    // Direction cone along -Z representing viewing frustum.
    let tip = [0.0f32, 0.0, -0.7];
    let z_far = -2.8f32;
    let cone_r = 1.0f32;
    for si in 0..segs {
        let a0 = std::f32::consts::TAU * si as f32 / segs as f32;
        let a1 = std::f32::consts::TAU * (si + 1) as f32 / segs as f32;
        let p0 = [cone_r * a0.cos(), cone_r * a0.sin(), z_far];
        let p1 = [cone_r * a1.cos(), cone_r * a1.sin(), z_far];
        let mid = (a0 + a1) * 0.5;
        let n = [mid.cos() * 0.9, mid.sin() * 0.9, 0.43];
        push(tip, n);
        push(p0, n);
        push(p1, n);
    }
    out
}

/// Builds perimeter walls dropping from the bathymetry boundary down to `floor_z`.
fn build_skirt_vertices(snap: &GridSnapshot, floor_z: f32) -> Vec<f32> {
    let (bw, bh) = snap.bathy_size;
    let [cx, cy] = snap.cell_size;
    let mut out = Vec::with_capacity((bw + bh) * 24);
    let mut quad = |a: [f32; 3], b: [f32; 3], c: [f32; 3], d: [f32; 3], n: [f32; 3]| {
        for v in [a, b, c, a, c, d] {
            out.extend_from_slice(&[v[0], v[1], v[2], n[0], n[1], n[2]]);
        }
    };
    let h = |x: usize, y: usize| snap.bathymetry[y * bw + x];
    // South edge (y = 0)
    for x in 0..bw - 1 {
        let (x0, x1, y) = ((x + 1) as f32 * cx, (x + 2) as f32 * cx, cy);
        quad([x0, y, h(x, 0)], [x0, y, floor_z], [x1, y, floor_z], [x1, y, h(x + 1, 0)], [0.0, -1.0, 0.0]);
    }
    // North edge (y = bh - 1)
    let ny = bh as f32 * cy;
    for x in 0..bw - 1 {
        let (x0, x1) = ((x + 1) as f32 * cx, (x + 2) as f32 * cx);
        quad([x1, ny, h(x + 1, bh - 1)], [x1, ny, floor_z], [x0, ny, floor_z], [x0, ny, h(x, bh - 1)], [0.0, 1.0, 0.0]);
    }
    // West edge (x = 0)
    for y in 0..bh - 1 {
        let (y0, y1) = ((y + 1) as f32 * cy, (y + 2) as f32 * cy);
        quad([cx, y1, h(0, y + 1)], [cx, y1, floor_z], [cx, y0, floor_z], [cx, y0, h(0, y)], [-1.0, 0.0, 0.0]);
    }
    // East edge (x = bw - 1)
    let ex = bw as f32 * cx;
    for y in 0..bh - 1 {
        let (y0, y1) = ((y + 1) as f32 * cy, (y + 2) as f32 * cy);
        quad([ex, y0, h(bw - 1, y)], [ex, y0, floor_z], [ex, y1, floor_z], [ex, y1, h(bw - 1, y + 1)], [1.0, 0.0, 0.0]);
    }
    // Bottom plinth cap
    quad([cx, cy, floor_z], [cx, ny, floor_z], [ex, ny, floor_z], [ex, cy, floor_z], [0.0, 0.0, -1.0]);
    out
}

fn grid_mesh(gl: &glow::Context, w: usize, h: usize) -> Result<gl::Mesh, String> {
    let mut positions = Vec::with_capacity(w * h * 2);
    for y in 0..h {
        for x in 0..w {
            positions.push(x as f32 + 0.5);
            positions.push(y as f32 + 0.5);
        }
    }
    gl::Mesh::new(gl, &positions, Some(&grid_indices(w, h)))
}

struct RemoteRenderer {
    bathy_prog: Program,
    water_opaque_prog: Program,
    water_trans_prog: Program,
    snow_prog: Program,
    skirt_prog: Program,
    avatar_prog: Program,
    color_map_tex: glow::Texture,
    depth_tex: glow::Texture,
    depth_size: (usize, usize),
    bathy_tex: Option<glow::Texture>,
    water_tex: Option<glow::Texture>,
    snow_tex: Option<glow::Texture>,
    bathy_mesh: Option<gl::Mesh>,
    water_mesh: Option<gl::Mesh>,
    skirt_mesh: Mesh3D,
    avatar_mesh: Mesh3D,
    grid_size: (usize, usize),
    bathy_size: (usize, usize),
    uploaded_seq: u64,
    uploaded_look: u64,
}

impl RemoteRenderer {
    fn new(gl: &glow::Context, shaders: &Path) -> Result<Self, String> {
        let load = |vs: &str, fs: &str, label: &str| -> Result<Program, String> {
            let vsrc = gl::shader_source(shaders, vs)?;
            let fsrc = gl::shader_source(shaders, fs)?;
            Program::new(gl, label, &[&vsrc], &[&fsrc])
        };
        let bathy_prog = load("RemoteBathymetry.vs", "RemoteBathymetry.fs", "RemoteBathymetry")?;
        let water_opaque_prog = load("RemoteWater.vs", "RemoteWaterOpaque.fs", "RemoteWaterOpaque")?;
        let water_trans_prog = load("RemoteWater.vs", "RemoteWaterTransparent.fs", "RemoteWaterTransparent")?;
        let snow_prog = load("RemoteSnow.vs", "RemoteSnow.fs", "RemoteSnow")?;
        let skirt_prog = load("RemoteSkirt.vs", "RemoteSkirt.fs", "RemoteSkirt")?;
        let avatar_prog = load("RemoteAvatar.vs", "RemoteAvatar.fs", "RemoteAvatar")?;

        bathy_prog.bind(gl);
        bathy_prog.int(gl, "bathymetrySampler", 0);
        bathy_prog.int(gl, "elevationColorMap", 1);

        water_opaque_prog.bind(gl);
        water_opaque_prog.int(gl, "waterSampler", 0);
        water_opaque_prog.int(gl, "bathymetrySampler", 1);

        water_trans_prog.bind(gl);
        water_trans_prog.int(gl, "waterSampler", 0);
        water_trans_prog.int(gl, "bathymetrySampler", 1);
        water_trans_prog.int(gl, "depthSampler", 2);

        snow_prog.bind(gl);
        snow_prog.int(gl, "snowSampler", 0);
        snow_prog.int(gl, "bathymetrySampler", 1);

        let color_map_tex = unsafe {
            let t = gl.create_texture()?;
            gl.bind_texture(glow::TEXTURE_1D, Some(t));
            gl.tex_parameter_i32(glow::TEXTURE_1D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_1D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_1D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
            let default = LookState::default();
            gl.tex_image_1d(glow::TEXTURE_1D, 0, glow::RGB8 as i32, 256, 0, glow::RGB, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(Some(&default.lut_rgb)));
            gl.bind_texture(glow::TEXTURE_1D, None);
            t
        };
        let depth_tex = gl::rect_texture(gl, glow::DEPTH_COMPONENT24, 1, 1, glow::DEPTH_COMPONENT, glow::UNSIGNED_INT, None)?;
        let skirt_mesh = Mesh3D::from_interleaved(gl, &[])?;
        let avatar_mesh = Mesh3D::from_interleaved(gl, &build_avatar_geometry())?;

        Ok(RemoteRenderer {
            bathy_prog,
            water_opaque_prog,
            water_trans_prog,
            snow_prog,
            skirt_prog,
            avatar_prog,
            color_map_tex,
            depth_tex,
            depth_size: (1, 1),
            bathy_tex: None,
            water_tex: None,
            snow_tex: None,
            bathy_mesh: None,
            water_mesh: None,
            skirt_mesh,
            avatar_mesh,
            grid_size: (0, 0),
            bathy_size: (0, 0),
            uploaded_seq: 0,
            uploaded_look: 0,
        })
    }

    fn ensure_grid(&mut self, gl: &glow::Context, snap: &GridSnapshot) -> Result<(), String> {
        if self.grid_size == snap.grid_size && self.bathy_tex.is_some() {
            return Ok(());
        }
        self.delete_grid(gl);
        let (gw, gh) = snap.grid_size;
        let (bw, bh) = snap.bathy_size;
        self.bathy_tex = Some(gl::rect_texture(gl, glow::R32F, bw, bh, glow::RED, glow::FLOAT, None)?);
        self.water_tex = Some(gl::rect_texture(gl, glow::R32F, gw, gh, glow::RED, glow::FLOAT, None)?);
        self.snow_tex = Some(gl::rect_texture(gl, glow::R32F, gw, gh, glow::RED, glow::FLOAT, None)?);
        self.bathy_mesh = Some(grid_mesh(gl, bw, bh)?);
        self.water_mesh = Some(grid_mesh(gl, gw, gh)?);
        self.grid_size = snap.grid_size;
        self.bathy_size = snap.bathy_size;
        self.uploaded_seq = 0;
        Ok(())
    }

    fn upload_snapshot(&mut self, gl: &glow::Context, snap: &GridSnapshot) -> Result<(), String> {
        self.ensure_grid(gl, snap)?;
        if self.uploaded_seq == snap.seq && self.uploaded_seq != 0 {
            return Ok(());
        }
        let (bw, bh) = snap.bathy_size;
        let (gw, gh) = snap.grid_size;
        unsafe {
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            gl.bind_texture(glow::TEXTURE_RECTANGLE, self.bathy_tex);
            gl.tex_sub_image_2d(glow::TEXTURE_RECTANGLE, 0, 0, 0, bw as i32, bh as i32, glow::RED, glow::FLOAT, glow::PixelUnpackData::Slice(Some(gl::bytes_of(&snap.bathymetry))));
            gl.bind_texture(glow::TEXTURE_RECTANGLE, self.water_tex);
            gl.tex_sub_image_2d(glow::TEXTURE_RECTANGLE, 0, 0, 0, gw as i32, gh as i32, glow::RED, glow::FLOAT, glow::PixelUnpackData::Slice(Some(gl::bytes_of(&snap.water_level))));
            gl.bind_texture(glow::TEXTURE_RECTANGLE, self.snow_tex);
            gl.tex_sub_image_2d(glow::TEXTURE_RECTANGLE, 0, 0, 0, gw as i32, gh as i32, glow::RED, glow::FLOAT, glow::PixelUnpackData::Slice(Some(gl::bytes_of(&snap.snow_height))));
            gl.bind_texture(glow::TEXTURE_RECTANGLE, None);
        }
        let floor_z = snap.quant.min - (snap.quant.max - snap.quant.min) * 0.12;
        self.skirt_mesh.update(gl, &build_skirt_vertices(snap, floor_z));
        self.uploaded_seq = snap.seq;
        Ok(())
    }

    fn upload_color_map(&mut self, gl: &glow::Context, version: u64, lut_rgb: &[u8]) {
        if self.uploaded_look == version || lut_rgb.len() != 256 * 3 {
            return;
        }
        unsafe {
            gl.bind_texture(glow::TEXTURE_1D, Some(self.color_map_tex));
            gl.tex_image_1d(glow::TEXTURE_1D, 0, glow::RGB8 as i32, 256, 0, glow::RGB, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(Some(lut_rgb)));
            gl.bind_texture(glow::TEXTURE_1D, None);
        }
        self.uploaded_look = version;
    }

    fn ensure_depth_tex(&mut self, gl: &glow::Context, viewport: (usize, usize)) {
        if self.depth_size != viewport && viewport.0 > 0 && viewport.1 > 0 {
            unsafe {
                gl.bind_texture(glow::TEXTURE_RECTANGLE, Some(self.depth_tex));
                gl.tex_image_2d(glow::TEXTURE_RECTANGLE, 0, glow::DEPTH_COMPONENT24 as i32, viewport.0 as i32, viewport.1 as i32, 0, glow::DEPTH_COMPONENT, glow::UNSIGNED_INT, glow::PixelUnpackData::Slice(None));
                gl.bind_texture(glow::TEXTURE_RECTANGLE, None);
            }
            self.depth_size = viewport;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw(
        &mut self,
        gl: &glow::Context,
        viewport: (usize, usize),
        camera: &Camera,
        snap: &GridSnapshot,
        look: &LookState,
        show_contours: bool,
        show_water: bool,
        show_snow: bool,
        show_skirt: bool,
        show_avatars: bool,
        wireframe: bool,
        own_id: u32,
        viewers: &[ViewerPose],
    ) {
        let (vw, vh) = viewport;
        if vw == 0 || vh == 0 {
            return;
        }
        let ext = snap.grid_extent();
        let proj = camera.proj_matrix(vw as f64 / vh as f64, ext);
        let view = camera.view_matrix();
        let vp = geom::mul(&proj, &view);
        let vp_f = gl::column_major(&vp);
        let (eye, _) = camera.eye_and_dir();
        let eye_f = [eye[0] as f32, eye[1] as f32, eye[2] as f32];
        let sun = [-0.3f32, 0.4, 1.0];
        let (bmin, bmax) = snap.bathymetry_domain();
        let inside_domain = eye_f[0] >= bmin[0] && eye_f[0] <= bmax[0] && eye_f[1] >= bmin[1] && eye_f[1] <= bmax[1];
        let underwater = show_water && snap.has_water && inside_domain && eye_f[2] <= snap.calc_water_level(eye_f[0], eye_f[1]);
        let undersnow = show_snow && snap.has_snow && inside_domain && eye_f[2] <= snap.calc_bathymetry(eye_f[0], eye_f[1]) + snap.calc_snow_height(eye_f[0], eye_f[1]);

        unsafe {
            gl.viewport(0, 0, vw as i32, vh as i32);
            if undersnow {
                gl.clear_color(0.95, 0.96, 0.99, 1.0);
                gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
                return;
            }
            if underwater {
                gl.clear_color(look.water_color[0] * 0.45, look.water_color[1] * 0.55 + 0.1, look.water_color[2] * 0.75 + 0.12, 1.0);
            } else {
                gl.clear_color(0.06, 0.08, 0.11, 1.0);
            }
            gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
            gl.enable(glow::DEPTH_TEST);
            gl.depth_func(glow::LEQUAL);
            gl.disable(glow::BLEND);
            gl.polygon_mode(glow::FRONT_AND_BACK, if wireframe { glow::LINE } else { glow::FILL });
        }

        let (Some(bathy_tex), Some(water_tex), Some(snow_tex)) = (self.bathy_tex, self.water_tex, self.snow_tex) else { return };
        let (Some(bathy_vao), Some(water_vao)) = (self.bathy_mesh.as_ref().map(|m| m.vao), self.water_mesh.as_ref().map(|m| m.vao)) else { return };
        let [bw, bh] = [snap.bathy_size.0, snap.bathy_size.1];
        let [gw, gh] = [snap.grid_size.0, snap.grid_size.1];
        let scale_c = 1.0 / (look.color_max - look.color_min).max(1e-3);
        let offset_c = -look.color_min * scale_c;
        let threshold = (snap.quant.step() * 1.5).max(0.02);

        // 1. Bathymetry (sand) surface.
        self.bathy_prog.bind(gl);
        unsafe {
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_RECTANGLE, Some(bathy_tex));
            gl.active_texture(glow::TEXTURE1);
            gl.bind_texture(glow::TEXTURE_1D, Some(self.color_map_tex));
            gl.uniform_2_f32(self.bathy_prog.uniform_location("bathymetryCellSize"), snap.cell_size[0], snap.cell_size[1]);
            gl.uniform_2_f32(self.bathy_prog.uniform_location("bathymetryMaxCoord"), bw as f32 - 0.5, bh as f32 - 0.5);
            gl.uniform_matrix_4_f32_slice(self.bathy_prog.uniform_location("viewProj"), false, &vp_f);
            gl.uniform_3_f32(self.bathy_prog.uniform_location("eyePos"), eye_f[0], eye_f[1], eye_f[2]);
            gl.uniform_2_f32(self.bathy_prog.uniform_location("colorMapScale"), scale_c, offset_c);
            gl.uniform_1_i32(self.bathy_prog.uniform_location("useContours"), i32::from(show_contours));
            gl.uniform_1_f32(self.bathy_prog.uniform_location("contourSpacing"), look.contour_spacing.max(0.1));
            gl.uniform_3_f32(self.bathy_prog.uniform_location("sunDir"), sun[0], sun[1], sun[2]);
            gl.uniform_3_f32(self.bathy_prog.uniform_location("waterColor"), look.water_color[0] * 0.65 + 0.05, look.water_color[1] * 0.65 + 0.14, look.water_color[2] * 0.65 + 0.25);
            gl.uniform_1_f32(self.bathy_prog.uniform_location("fogOpacity"), if underwater { 0.06 } else { 0.0 });
            gl.bind_vertex_array(Some(bathy_vao));
            gl.draw_elements(glow::TRIANGLES, ((bw - 1) * (bh - 1) * 6) as i32, glow::UNSIGNED_INT, 0);
            gl.bind_vertex_array(None);
        }

        // 2. Solid diorama skirt walls.
        if show_skirt && !wireframe {
            self.skirt_prog.bind(gl);
            unsafe {
                gl.uniform_matrix_4_f32_slice(self.skirt_prog.uniform_location("viewProj"), false, &vp_f);
                gl.uniform_3_f32(self.skirt_prog.uniform_location("sunDir"), sun[0], sun[1], sun[2]);
                let floor_z = snap.quant.min - (snap.quant.max - snap.quant.min) * 0.12;
                gl.uniform_2_f32(self.skirt_prog.uniform_location("zRange"), floor_z, snap.quant.max);
            }
            self.skirt_mesh.draw(gl);
        }

        // 3. Other connected viewer avatars.
        if show_avatars && !wireframe {
            let scale = (ext[0].hypot(ext[1]) * 0.025).max(1.0) as f64;
            self.avatar_prog.bind(gl);
            unsafe {
                gl.uniform_matrix_4_f32_slice(self.avatar_prog.uniform_location("viewProj"), false, &vp_f);
                gl.uniform_3_f32(self.avatar_prog.uniform_location("sunDir"), sun[0], sun[1], sun[2]);
                gl.uniform_3_f32(self.avatar_prog.uniform_location("color"), 0.96, 0.32, 0.26);
            }
            for v in viewers {
                if v.id == own_id {
                    continue;
                }
                let model = avatar_model_matrix(v.pos.map(f64::from), v.dir.map(f64::from), scale);
                unsafe {
                    gl.uniform_matrix_4_f32_slice(self.avatar_prog.uniform_location("model"), false, &gl::column_major(&model));
                }
                self.avatar_mesh.draw(gl);
            }
        }

        // 4. Water surface (opaque underside, then Beer-Lambert + Fresnel transparent surface).
        if show_water && snap.has_water {
            unsafe {
                gl.active_texture(glow::TEXTURE0);
                gl.bind_texture(glow::TEXTURE_RECTANGLE, Some(water_tex));
                gl.active_texture(glow::TEXTURE1);
                gl.bind_texture(glow::TEXTURE_RECTANGLE, Some(bathy_tex));
            }
            // Back-face opaque underside.
            self.water_opaque_prog.bind(gl);
            unsafe {
                gl.uniform_2_f32(self.water_opaque_prog.uniform_location("waterCellSize"), snap.cell_size[0], snap.cell_size[1]);
                gl.uniform_2_f32(self.water_opaque_prog.uniform_location("waterMaxCoord"), gw as f32 - 0.5, gh as f32 - 0.5);
                gl.uniform_matrix_4_f32_slice(self.water_opaque_prog.uniform_location("viewProj"), false, &vp_f);
                gl.uniform_1_f32(self.water_opaque_prog.uniform_location("waterDepthThreshold"), threshold);
                gl.uniform_3_f32(self.water_opaque_prog.uniform_location("waterColor"), look.water_color[0], look.water_color[1], look.water_color[2]);
                gl.uniform_3_f32(self.water_opaque_prog.uniform_location("sunDir"), sun[0], sun[1], sun[2]);
                gl.enable(glow::CULL_FACE);
                gl.cull_face(glow::FRONT);
                gl.bind_vertex_array(Some(water_vao));
                gl.draw_elements(glow::TRIANGLES, ((gw - 1) * (gh - 1) * 6) as i32, glow::UNSIGNED_INT, 0);
                gl.bind_vertex_array(None);
                gl.cull_face(glow::BACK);
                gl.disable(glow::CULL_FACE);
            }
            // Front-face transparent pass with depth-buffer optical thickness absorption.
            if !underwater {
                self.ensure_depth_tex(gl, viewport);
                let inv_svp = geom::invert(&geom::mul(&screen_from_clip(vw as f64, vh as f64), &vp)).unwrap_or(geom::IDENTITY);
                unsafe {
                    gl.active_texture(glow::TEXTURE2);
                    gl.bind_texture(glow::TEXTURE_RECTANGLE, Some(self.depth_tex));
                    gl.copy_tex_sub_image_2d(glow::TEXTURE_RECTANGLE, 0, 0, 0, 0, 0, vw as i32, vh as i32);
                }
                self.water_trans_prog.bind(gl);
                unsafe {
                    gl.uniform_2_f32(self.water_trans_prog.uniform_location("waterCellSize"), snap.cell_size[0], snap.cell_size[1]);
                    gl.uniform_2_f32(self.water_trans_prog.uniform_location("waterMaxCoord"), gw as f32 - 0.5, gh as f32 - 0.5);
                    gl.uniform_matrix_4_f32_slice(self.water_trans_prog.uniform_location("viewProj"), false, &vp_f);
                    gl.uniform_matrix_4_f32_slice(self.water_trans_prog.uniform_location("invScreenViewProj"), false, &gl::column_major(&inv_svp));
                    gl.uniform_1_f32(self.water_trans_prog.uniform_location("waterOpacity"), look.water_opacity);
                    gl.uniform_1_f32(self.water_trans_prog.uniform_location("waterDepthThreshold"), threshold);
                    gl.uniform_3_f32(self.water_trans_prog.uniform_location("waterColor"), look.water_color[0] * 0.65 + 0.08, look.water_color[1] * 0.72 + 0.16, look.water_color[2] * 0.78 + 0.22);
                    gl.uniform_3_f32(self.water_trans_prog.uniform_location("reflectionColor"), look.water_reflection_color[0], look.water_reflection_color[1], look.water_reflection_color[2]);
                    gl.uniform_3_f32(self.water_trans_prog.uniform_location("eyePos"), eye_f[0], eye_f[1], eye_f[2]);
                    gl.uniform_3_f32(self.water_trans_prog.uniform_location("sunDir"), sun[0], sun[1], sun[2]);
                    gl.enable(glow::BLEND);
                    gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
                    gl.depth_mask(false);
                    gl.enable(glow::CULL_FACE);
                    gl.cull_face(glow::BACK);
                    gl.bind_vertex_array(Some(water_vao));
                    gl.draw_elements(glow::TRIANGLES, ((gw - 1) * (gh - 1) * 6) as i32, glow::UNSIGNED_INT, 0);
                    gl.bind_vertex_array(None);
                    gl.disable(glow::CULL_FACE);
                    gl.depth_mask(true);
                    gl.disable(glow::BLEND);
                }
            }
        }

        // 5. Snow surface.
        if show_snow && snap.has_snow {
            self.snow_prog.bind(gl);
            unsafe {
                gl.active_texture(glow::TEXTURE0);
                gl.bind_texture(glow::TEXTURE_RECTANGLE, Some(snow_tex));
                gl.active_texture(glow::TEXTURE1);
                gl.bind_texture(glow::TEXTURE_RECTANGLE, Some(bathy_tex));
                gl.uniform_2_f32(self.snow_prog.uniform_location("waterCellSize"), snap.cell_size[0], snap.cell_size[1]);
                gl.uniform_2_f32(self.snow_prog.uniform_location("waterMaxCoord"), gw as f32 - 0.5, gh as f32 - 0.5);
                gl.uniform_matrix_4_f32_slice(self.snow_prog.uniform_location("viewProj"), false, &vp_f);
                gl.uniform_1_f32(self.snow_prog.uniform_location("snowHeightThreshold"), threshold);
                gl.uniform_3_f32(self.snow_prog.uniform_location("sunDir"), sun[0], sun[1], sun[2]);
                gl.bind_vertex_array(Some(water_vao));
                gl.draw_elements(glow::TRIANGLES, ((gw - 1) * (gh - 1) * 6) as i32, glow::UNSIGNED_INT, 0);
                gl.bind_vertex_array(None);
            }
        }

        unsafe {
            gl.polygon_mode(glow::FRONT_AND_BACK, glow::FILL);
            gl.active_texture(glow::TEXTURE0);
        }
    }

    fn delete_grid(&mut self, gl: &glow::Context) {
        unsafe {
            for t in [self.bathy_tex.take(), self.water_tex.take(), self.snow_tex.take()].into_iter().flatten() {
                gl.delete_texture(t);
            }
        }
        if let Some(m) = self.bathy_mesh.take() {
            m.delete(gl);
        }
        if let Some(m) = self.water_mesh.take() {
            m.delete(gl);
        }
    }

    fn delete(&mut self, gl: &glow::Context) {
        self.delete_grid(gl);
        self.skirt_mesh.delete(gl);
        self.avatar_mesh.delete(gl);
        unsafe {
            gl.delete_texture(self.color_map_tex);
            gl.delete_texture(self.depth_tex);
        }
        self.bathy_prog.delete(gl);
        self.water_opaque_prog.delete(gl);
        self.water_trans_prog.delete(gl);
        self.snow_prog.delete(gl);
        self.skirt_prog.delete(gl);
        self.avatar_prog.delete(gl);
    }
}

struct ViewerWin {
    egui: Option<egui_glow::EguiGlow>,
    gl: Arc<glow::Context>,
    renderer: RemoteRenderer,
    surface: Surface<WindowSurface>,
    context: PossiblyCurrentContext,
    window: Window,
}

impl ViewerWin {
    fn destroy(&mut self) {
        if let Some(mut e) = self.egui.take() {
            e.destroy();
        }
        self.renderer.delete(&self.gl);
    }
}

struct ViewerApp {
    opts: ViewerOptions,
    client: RemoteClient,
    win: Option<ViewerWin>,
    camera: Camera,
    camera_initialized: bool,
    snapshot: Option<Arc<GridSnapshot>>,
    snapshot_version: u64,
    look: LookState,
    look_version: u64,
    local_lut_override: Option<(Vec<u8>, f32, f32)>,
    local_lut_version: u64,
    show_contours: bool,
    show_water: bool,
    show_snow: bool,
    show_skirt: bool,
    show_avatars: bool,
    show_hud: bool,
    wireframe: bool,
    dragging: Option<MouseButton>,
    last_cursor: Option<(f64, f64)>,
    held_keys: HashSet<String>,
    last_tick: Instant,
    displayed_frames: u64,
    error: Option<String>,
}

fn load_local_colormap(path: &Path) -> Result<(Vec<u8>, f32, f32), String> {
    let map = ColorMap::load(path)?;
    let mut rgb = Vec::with_capacity(256 * 3);
    for e in &map.entries {
        rgb.push((e[0].clamp(0.0, 1.0) * 255.0) as u8);
        rgb.push((e[1].clamp(0.0, 1.0) * 255.0) as u8);
        rgb.push((e[2].clamp(0.0, 1.0) * 255.0) as u8);
    }
    Ok((rgb, map.min as f32, map.max as f32))
}

fn key_label(key: &Key) -> Option<String> {
    match key.as_ref() {
        Key::Character(c) => Some(c.to_ascii_lowercase()),
        Key::Named(NamedKey::Shift) => Some("Shift".into()),
        Key::Named(n) => Some(format!("{n:?}")),
        _ => None,
    }
}

impl ViewerApp {
    fn open_window(&mut self, el: &ActiveEventLoop) -> Result<(), String> {
        let (w, h) = self.opts.window.unwrap_or((1280, 800));
        let attrs = Window::default_attributes()
            .with_title(format!("AR Sandbox TC 3D Viewer — {}", self.opts.target))
            .with_inner_size(winit::dpi::LogicalSize::new(w, h));
        let (window, config) = DisplayBuilder::new()
            .with_window_attributes(Some(attrs))
            .build(el, ConfigTemplateBuilder::new().with_depth_size(24), |mut cs| cs.next().expect("a GL config"))
            .map_err(|e| format!("Cannot create viewer window: {e}"))?;
        let window = window.ok_or("Cannot create viewer window.")?;
        let raw = window.window_handle().map_err(|e| e.to_string())?.as_raw();
        let ctx_attrs = ContextAttributesBuilder::new()
            .with_profile(GlProfile::Core)
            .with_context_api(ContextApi::OpenGl(Some(Version::new(3, 3))))
            .build(Some(raw));
        let display = config.display();
        let not_current = unsafe { display.create_context(&config, &ctx_attrs) }.map_err(|e| format!("OpenGL 3.3 required: {e}"))?;
        let surf_attrs = window.build_surface_attributes(SurfaceAttributesBuilder::new()).map_err(|e| e.to_string())?;
        let surface = unsafe { display.create_window_surface(&config, &surf_attrs) }.map_err(|e| format!("Cannot create GL surface: {e}"))?;
        let context = not_current.make_current(&surface).map_err(|e| format!("Cannot activate GL context: {e}"))?;
        let _ = surface.set_swap_interval(&context, SwapInterval::Wait(NonZeroU32::MIN));
        let gl = Arc::new(unsafe { glow::Context::from_loader_function_cstr(|s| display.get_proc_address(s)) });
        let renderer = RemoteRenderer::new(&gl, &self.opts.shaders)?;
        self.win = Some(ViewerWin { egui: None, gl, renderer, surface, context, window });
        Ok(())
    }

    fn save_screenshot(&self, path: &Path) {
        let Some(win) = &self.win else { return };
        let size = win.window.inner_size();
        let (w, h) = (size.width as usize, size.height as usize);
        if w == 0 || h == 0 {
            return;
        }
        let pic = Picture { width: w, height: h, rgb: gl::read_window_rgb(&win.gl, w, h) };
        if let Err(e) = pic.write_png(path) {
            crate::log::warn(&format!("Cannot write {}: {e}", path.display()));
        }
    }

    fn draw_hud(&mut self, el: &ActiveEventLoop) {
        let Some(win) = self.win.as_mut() else { return };
        let stats = self.client.stats();
        let egui = win.egui.get_or_insert_with(|| egui_glow::EguiGlow::new(el, win.gl.clone(), None, Some(win.window.scale_factor() as f32), false));
        let mut reset_cam = false;
        let mut toggle_mode = false;
        egui.run(&win.window, |ui| {
            let panel = egui::Frame::new().fill(egui::Color32::from_black_alpha(190)).inner_margin(10.0).corner_radius(6.0);
            if !stats.connected && self.snapshot.is_none() {
                egui::Area::new(egui::Id::unique("wait_banner")).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(ui.ctx(), |ui| {
                    panel.show(ui, |ui| {
                        ui.heading("AR Sandbox TC — 3D Remote Viewer");
                        ui.label(&stats.status);
                        ui.label("Press Esc to close.");
                    });
                });
                return;
            }
            if !self.show_hud {
                return;
            }
            egui::Area::new(egui::Id::unique("remote_hud")).anchor(egui::Align2::LEFT_TOP, [12.0, 12.0]).show(ui.ctx(), |ui| {
                panel.show(ui, |ui| {
                    ui.set_max_width(300.0);
                    ui.strong(if stats.connected { "3D Stream Connected" } else { "3D Stream Reconnecting" });
                    ui.label(&stats.status);
                    if stats.last_raw_bytes > 0 {
                        let ratio = stats.last_raw_bytes as f64 / stats.last_packet_bytes.max(1) as f64;
                        let kbps = stats.bytes_per_sec / 1024.0;
                        ui.label(format!(
                            "{:.1} fps (srv {:.0}) · {:.0} KB/s · {:.1}× ({})",
                            stats.recv_fps,
                            stats.server_fps,
                            kbps,
                            ratio,
                            if stats.last_was_keyframe { "key" } else { "delta" }
                        ));
                        ui.label(format!("Grid {}×{} · {} keys / {} deltas / {} resyncs", stats.grid_size.0, stats.grid_size.1, stats.keyframes, stats.deltas, stats.resyncs));
                    }
                    ui.separator();
                    ui.horizontal(|ui| {
                        let mode_label = if self.camera.mode == CameraMode::Orbit { "Mode: Orbit (Tab)" } else { "Mode: Fly (Tab)" };
                        if ui.button(mode_label).clicked() {
                            toggle_mode = true;
                        }
                        if ui.button("Reset (R)").clicked() {
                            reset_cam = true;
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.checkbox(&mut self.show_contours, "Contours (C)");
                        ui.checkbox(&mut self.show_water, "Water (W)");
                        ui.checkbox(&mut self.show_snow, "Snow");
                        ui.checkbox(&mut self.show_skirt, "Base");
                        ui.checkbox(&mut self.show_avatars, "Viewers");
                        ui.checkbox(&mut self.wireframe, "Wire (M)");
                    });
                    ui.small("Drag: orbit/look · Right-drag: pan · Scroll: zoom · F: focus · Tab: fly · H: HUD");
                });
            });
        });
        unsafe { win.gl.disable(glow::FRAMEBUFFER_SRGB) };
        egui.paint(&win.window);
        unsafe {
            win.gl.disable(glow::BLEND);
            win.gl.disable(glow::SCISSOR_TEST);
            win.gl.enable(glow::DEPTH_TEST);
        }
        if toggle_mode {
            let next = if self.camera.mode == CameraMode::Orbit { CameraMode::Fly } else { CameraMode::Orbit };
            self.camera.set_mode(next);
        }
        if reset_cam {
            if let Some(s) = &self.snapshot {
                self.camera.reset_for(s);
            }
        }
    }

    fn redraw(&mut self, el: &ActiveEventLoop) {
        let now = Instant::now();
        let dt = now.duration_since(self.last_tick).as_secs_f64().min(0.1);
        self.last_tick = now;

        let mut got_new_frame = false;
        if let Some((ver, snap)) = self.client.poll_snapshot(self.snapshot_version) {
            self.snapshot_version = ver;
            if !self.camera_initialized {
                self.camera.reset_for(&snap);
                self.camera_initialized = true;
            }
            self.snapshot = Some(snap);
            got_new_frame = true;
        }
        if let Some((ver, look)) = self.client.poll_look(self.look_version) {
            self.look_version = ver;
            self.look = look;
        }
        if let Some(snap) = &self.snapshot {
            self.camera.step_fly(&self.held_keys, dt, snap.grid_extent());
        }
        let (own_id, viewers) = self.client.viewers();
        if self.camera_initialized {
            let (eye, dir) = self.camera.eye_and_dir();
            self.client.send_pose(eye.map(|v| v as f32), dir.map(|v| v as f32));
        }

        let Some(win) = self.win.as_mut() else { return };
        let size = win.window.inner_size();
        let viewport = (size.width as usize, size.height as usize);
        if let Some(snap) = &self.snapshot {
            if let Err(e) = win.renderer.upload_snapshot(&win.gl, snap) {
                self.error = Some(e);
                el.exit();
                return;
            }
            let effective_look = match &self.local_lut_override {
                Some((lut, lo, hi)) => {
                    win.renderer.upload_color_map(&win.gl, self.local_lut_version, lut);
                    LookState { color_min: *lo, color_max: *hi, ..self.look.clone() }
                }
                None => {
                    win.renderer.upload_color_map(&win.gl, self.look_version.max(1), &self.look.lut_rgb);
                    self.look.clone()
                }
            };
            win.renderer.draw(
                &win.gl,
                viewport,
                &self.camera,
                snap,
                &effective_look,
                self.show_contours,
                self.show_water,
                self.show_snow,
                self.show_skirt,
                self.show_avatars,
                self.wireframe,
                own_id,
                &viewers,
            );
            if got_new_frame {
                self.displayed_frames += 1;
            }
        } else {
            unsafe {
                win.gl.viewport(0, 0, viewport.0 as i32, viewport.1 as i32);
                win.gl.clear_color(0.06, 0.08, 0.11, 1.0);
                win.gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
            }
        }
        self.draw_hud(el);
        if let Some(win) = &self.win {
            if let Err(e) = win.surface.swap_buffers(&win.context) {
                crate::log::warn(&format!("Cannot show viewer frame: {e}"));
            }
        }
        if got_new_frame {
            let targets: Vec<PathBuf> = self.opts.screenshots.iter().filter(|(f, _)| *f == self.displayed_frames).map(|(_, p)| p.clone()).collect();
            for p in targets {
                self.save_screenshot(&p);
            }
            if let Some(limit) = self.opts.frames {
                if self.displayed_frames >= limit {
                    el.exit();
                }
            }
        }
    }
}

impl ApplicationHandler<()> for ViewerApp {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.win.is_none() {
            if let Err(e) = self.open_window(el) {
                self.error = Some(e);
                el.exit();
            }
        }
    }

    fn user_event(&mut self, _el: &ActiveEventLoop, _event: ()) {
        if let Some(win) = &self.win {
            win.window.request_redraw();
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let mut consumed = false;
        if let Some(win) = self.win.as_mut() {
            if let Some(egui) = win.egui.as_mut() {
                if !matches!(&event, WindowEvent::RedrawRequested) {
                    consumed = egui.on_window_event(&win.window, &event).consumed;
                }
            }
        }
        match event {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::Resized(size) => {
                if let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) {
                    if let Some(win) = &self.win {
                        win.surface.resize(&win.context, w, h);
                        win.window.request_redraw();
                    }
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let Some(name) = key_label(&event.logical_key) else { return };
                let pressed = event.state == ElementState::Pressed;
                if pressed {
                    self.held_keys.insert(name.clone());
                } else {
                    self.held_keys.remove(&name);
                }
                if !pressed || event.repeat || consumed {
                    return;
                }
                match name.as_str() {
                    "Escape" => el.exit(),
                    "Tab" => {
                        let next = if self.camera.mode == CameraMode::Orbit { CameraMode::Fly } else { CameraMode::Orbit };
                        self.camera.set_mode(next);
                    }
                    "r" => {
                        if let Some(s) = &self.snapshot {
                            self.camera.reset_for(s);
                        }
                    }
                    "c" => self.show_contours = !self.show_contours,
                    "w" if self.camera.mode == CameraMode::Orbit => self.show_water = !self.show_water,
                    "m" => self.wireframe = !self.wireframe,
                    "h" => self.show_hud = !self.show_hud,
                    "f" => {
                        if let (Some(snap), Some((px, py)), Some(win)) = (&self.snapshot, self.last_cursor, &self.win) {
                            let sz = win.window.inner_size();
                            if let Some((p0, p1)) = self.camera.screen_ray(px, py, (sz.width as usize, sz.height as usize), snap.grid_extent()) {
                                let t = snap.intersect_line(p0, p1);
                                if t < 1.0 {
                                    let hit = [p0[0] + (p1[0] - p0[0]) * t, p0[1] + (p1[1] - p0[1]) * t, p0[2] + (p1[2] - p0[2]) * t];
                                    self.camera.target = hit;
                                }
                            }
                        }
                    }
                    "p" => self.save_screenshot(Path::new("remote-3d-screenshot.png")),
                    _ => {}
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if state == ElementState::Pressed && !consumed {
                    self.dragging = Some(button);
                } else if state == ElementState::Released && self.dragging == Some(button) {
                    self.dragging = None;
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                let cur = (position.x, position.y);
                if let (Some(prev), Some(btn)) = (self.last_cursor, self.dragging) {
                    let (dx, dy) = (cur.0 - prev.0, cur.1 - prev.1);
                    match self.camera.mode {
                        CameraMode::Orbit => match btn {
                            MouseButton::Left => {
                                self.camera.yaw -= dx * 0.007;
                                self.camera.pitch = (self.camera.pitch + dy * 0.007).clamp(-1.45, 1.52);
                            }
                            MouseButton::Right | MouseButton::Middle => {
                                let pan = self.camera.distance * 0.0014;
                                let right = [self.camera.yaw.cos(), self.camera.yaw.sin(), 0.0];
                                let fwd_h = [-self.camera.yaw.sin(), self.camera.yaw.cos(), 0.0];
                                self.camera.target = geom::add(self.camera.target, geom::scale(right, -dx * pan));
                                self.camera.target = geom::add(self.camera.target, geom::scale(fwd_h, dy * pan));
                            }
                            _ => {}
                        },
                        CameraMode::Fly => {
                            if btn == MouseButton::Left || btn == MouseButton::Right {
                                self.camera.fly_yaw -= dx * 0.005;
                                self.camera.fly_pitch = (self.camera.fly_pitch - dy * 0.005).clamp(-1.5, 1.5);
                            }
                        }
                    }
                }
                self.last_cursor = Some(cur);
            }
            WindowEvent::MouseWheel { delta, .. } if !consumed => {
                let scroll = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y as f64,
                    MouseScrollDelta::PixelDelta(p) => p.y / 60.0,
                };
                let factor = (1.0 - scroll * 0.12).clamp(0.5, 1.8);
                match self.camera.mode {
                    CameraMode::Orbit => self.camera.distance = (self.camera.distance * factor).clamp(8.0, 2500.0),
                    CameraMode::Fly => {
                        let (_, dir) = self.camera.eye_and_dir();
                        self.camera.fly_pos = geom::add(self.camera.fly_pos, geom::scale(dir, scroll * 8.0));
                    }
                }
            }
            WindowEvent::Focused(false) => {
                self.dragging = None;
                self.held_keys.clear();
            }
            WindowEvent::RedrawRequested => self.redraw(el),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _el: &ActiveEventLoop) {
        if let Some(win) = &self.win {
            win.window.request_redraw();
        }
    }

    fn exiting(&mut self, _el: &ActiveEventLoop) {
        if let Some(mut win) = self.win.take() {
            if win.context.make_current(&win.surface).is_ok() {
                win.destroy();
            }
        }
    }
}

/// Runs the standalone 3D remote sandbox viewer until Esc, window close, or `--frames`.
pub fn run(opts: ViewerOptions) -> Result<(), String> {
    let local_lut_override = match &opts.color_map {
        Some(p) => Some(load_local_colormap(p)?),
        None => None,
    };
    let el = EventLoop::<()>::with_user_event().build().map_err(|e| format!("Cannot open viewer display: {e}"))?;
    let proxy: EventLoopProxy<()> = el.create_proxy();
    let wake = Arc::new(move || {
        let _ = proxy.send_event(());
    });
    let client = RemoteClient::start(&opts.target, Some(wake))?;
    let mut app = ViewerApp {
        opts,
        client,
        win: None,
        camera: Camera::default(),
        camera_initialized: false,
        snapshot: None,
        snapshot_version: 0,
        look: LookState::default(),
        look_version: 0,
        local_lut_override,
        local_lut_version: u64::MAX,
        show_contours: true,
        show_water: true,
        show_snow: true,
        show_skirt: true,
        show_avatars: true,
        show_hud: true,
        wireframe: false,
        dragging: None,
        last_cursor: None,
        held_keys: HashSet::new(),
        last_tick: Instant::now(),
        displayed_frames: 0,
        error: None,
    };
    el.run_app(&mut app).map_err(|e| e.to_string())?;
    match app.error {
        Some(e) => Err(e),
        None => Ok(()),
    }
}
