// AR Sandbox TC: the water simulation (shallow water flowing over the sand, run on the graphics card).
// Supports four modular GPU backends:
//   - Compute (GL 4.3+): SoA R32F+RG32F KP07, 16x16+2 LDS halo tiling, Brodtkorb wet-tile early exit, GPU CFL
//   - Fragment (GL 3.3+): SoA R32F+RG32F KP07, async PBO CFL, dead-snow skip, once-per-frame rain disc
//   - Eco (GL 3.3+): Bates (2010) / de Almeida (2012) local inertial staggered-flux solver for weak GPUs
//   - Reference (GL 3.3+): original RGBA32F KP07 pipeline for bit-for-bit G1 / `--cpp-edge-walls` parity
// Copyright (C) 2026 the AR Sandbox TC authors. Based on WaterTable2.cpp, Sandbox.cpp, GlobalWaterTool.cpp and
// LocalWaterTool.cpp of the AR Sandbox by Oliver Kreylos.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

mod compute;
pub mod detail;
mod eco;
mod reference;
mod soa_frag;

use crate::boxlayout::BoxLayout;
use crate::geom::{self, Mat4, Plane, Vec3};
use crate::gl::{self, glow, Framebuffer, Mesh, Program};
use crate::settings::{WaterLookMode, WaterSolver};
use crate::terrain::{Terrain, WaterLook};
use glow::HasContext;
use std::path::Path;

use compute::ComputeBackend;
use eco::EcoBackend;
use reference::ReferenceBackend;
use soa_frag::SoaFragBackend;

/// The water's share of the settings (`settings::Settings`, names and defaults there), taken at start. Lengths are
/// in cm.
#[derive(Clone, Debug)]
pub struct WaterSettings {
    pub water_table_size: (usize, usize),
    pub water_solver: WaterSolver,
    pub water_look: WaterLookMode,
    /// Simulated seconds per real second; 0 or less runs no water at all.
    pub water_speed: f64,
    pub water_max_steps: u32,
    pub water_min_time_step: f32,
    pub water_amortize_cfl: bool,
    pub water_edge_walls: bool,
    /// TC only (`--cpp-edge-walls`): the C++ program's edge walls, which let water cross the box edge. For the
    /// comparisons with its recorded output; the sandbox itself has closed walls (owner, 2026-12-20).
    pub cpp_edge_walls: bool,
    pub rain_elevation_range: (f64, f64),
    /// cm/s of rain under the pointer while R is held (F dries at the same rate).
    pub rain_strength: f32,
    /// cm/s added everywhere while 1 is held (not scaled in the C++ program either).
    pub global_water_add_rate: f32,
    /// cm/s removed everywhere while 2 is held.
    pub global_water_drain_rate: f32,
    pub snow_line: f64,
    pub snow_melt: f64,
    /// Added to every cell per second; despite the name a positive value adds water (WaterTable2's waterDeposit).
    pub evaporation_rate: f64,
    /// TC only: radius of the rain disc under the pointer, in cm (the `rainRadius` setting; Vrui used 3 x its point
    /// pick distance).
    pub rain_radius: f64,
}

/// Math::clamp: never panics, unlike f64::clamp with a reversed range.
pub fn clamp(v: f64, min: f64, max: f64) -> f64 {
    if v < min {
        min
    } else if v > max {
        max
    } else {
        v
    }
}

/// The full-area source's rate after `addWater`: the sum, held within +-3 cm/s (Sandbox.cpp).
pub fn add_rate(rate: f32, delta: f32) -> f32 {
    (rate + delta).clamp(-3.0, 3.0)
}

/// A rain disc: centre in camera space, radius in cm, cm/s of water (negative dries).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rain {
    pub center: Vec3,
    pub radius: f64,
    pub strength: f32,
}

/// What adds or removes water in every step (the C++ render functions): the full-area source (cm/s, 0 for none)
/// and the rain disc under the pointer.
#[derive(Clone, Copy, Debug, Default)]
pub struct Adders {
    pub global: f32,
    pub rain: Option<Rain>,
}

/// Per-frame diagnostic counters for `SARNDBOX_BENCH=1` profiling.
#[derive(Clone, Copy, Debug, Default)]
pub struct WaterStats {
    pub backend: &'static str,
    pub steps: u32,
    pub active_tiles: u32,
    pub total_tiles: u32,
    pub sleeping: bool,
}

/// One vertex for the water-adding shader: camera-space position and the water amount.
type AddVertex = [f32; 4];

const RAIN_SEGMENTS: usize = 32;
const RAIN_POLYGON_LEN: usize = RAIN_SEGMENTS;
const RAIN_STRIP_LEN: usize = RAIN_SEGMENTS * 2 + 2;
/// Maximum vertices emitted for global quad (4) + rain polygon (32) + rain soft-edge strip (66).
const MAX_ADD_VERTICES: usize = 4 + RAIN_POLYGON_LEN + RAIN_STRIP_LEN;

/// Reduction tile edge (8x8 per pass).
pub(super) const REDUCE_TILE: usize = 8;
/// When reduced side lengths are at or below this threshold, finish the min-reduction on the CPU.
pub(super) const REDUCE_CPU_THRESHOLD: usize = 16;

/// Writes the rain disc's polygon and soft-edge strip into caller-provided buffers (zero heap allocation).
fn write_rain_disc(rain: &Rain, x: Vec3, y: Vec3, cell_size: [f32; 2], out: &mut [AddVertex]) -> (usize, usize) {
    let fudge = (cell_size[0] * cell_size[0] + cell_size[1] * cell_size[1]).sqrt() as f64 * 2.0;
    let inner = (rain.radius - fudge * 0.5).max(0.0);
    let outer = rain.radius + fudge * 0.5;
    let at = |p: Vec3, a: f32| [p[0] as f32, p[1] as f32, p[2] as f32, a];
    let point = |c: f64, s: f64, r: f64| geom::add(geom::add(rain.center, geom::scale(x, c * r)), geom::scale(y, s * r));
    let step_angle = 2.0 * std::f64::consts::PI / RAIN_SEGMENTS as f64;
    for i in 0..RAIN_SEGMENTS {
        let (s, c) = (step_angle * i as f64).sin_cos();
        out[i] = at(point(c, s, inner), rain.strength);
        out[RAIN_POLYGON_LEN + i * 2] = at(point(c, s, outer), 0.0);
        out[RAIN_POLYGON_LEN + i * 2 + 1] = at(point(c, s, inner), rain.strength);
    }
    out[RAIN_POLYGON_LEN + RAIN_SEGMENTS * 2] = out[RAIN_POLYGON_LEN];
    out[RAIN_POLYGON_LEN + RAIN_SEGMENTS * 2 + 1] = out[RAIN_POLYGON_LEN + 1];
    (RAIN_POLYGON_LEN, RAIN_STRIP_LEN)
}

/// The rain disc (Sandbox::renderRainDisk): a 32-sided polygon at full strength, then a strip whose strength falls to
/// 0 over two cell diagonals. `x` and `y` are the water grid's axes in camera space.
pub fn rain_disc(rain: &Rain, x: Vec3, y: Vec3, cell_size: [f32; 2]) -> (Vec<AddVertex>, Vec<AddVertex>) {
    let mut buf = [[0.0; 4]; RAIN_POLYGON_LEN + RAIN_STRIP_LEN];
    let (poly_len, strip_len) = write_rain_disc(rain, x, y, cell_size, &mut buf);
    (buf[..poly_len].to_vec(), buf[poly_len..poly_len + strip_len].to_vec())
}

/// The point on the base plane under a window pixel (cursor position, top row 0): the pixel's ray through the
/// inverse of the projection, cut with the plane. `None` if the ray runs along the plane.
pub fn pointer_on_plane(projection: &Mat4, plane: &Plane, viewport: (usize, usize), pixel: (f64, f64)) -> Option<Vec3> {
    let inv = geom::invert(projection)?;
    let x = 2.0 * pixel.0 / viewport.0 as f64 - 1.0;
    let y = 1.0 - 2.0 * pixel.1 / viewport.1 as f64;
    let p0 = geom::transform_point(&inv, [x, y, -1.0]);
    let d = geom::sub(geom::transform_point(&inv, [x, y, 1.0]), p0);
    let denom = geom::dot(plane.normal, d);
    if denom == 0.0 || !denom.is_finite() {
        return None;
    }
    Some(geom::add(p0, geom::scale(d, (plane.offset - geom::dot(plane.normal, p0)) / denom)))
}

/// WaterTable2's base transform, from camera space to upright elevation space: x along the box, z up from the base
/// plane, the origin at the corners' centroid. Returns it, its inverse and the corners projected onto the plane.
pub(crate) fn base_transform(layout: &BoxLayout) -> (Mat4, Mat4, [Vec3; 4]) {
    let plane = &layout.base_plane;
    let bpc = layout.corners.map(|c| plane.project(c));
    let mut c = [0.0; 3];
    for p in &bpc {
        c = geom::add(c, *p);
    }
    let c = geom::scale(c, 0.25);
    let normalize = |v: Vec3| {
        let m = geom::mag(v);
        [v[0] / m, v[1] / m, v[2] / m]
    };
    let x = geom::add(geom::sub(bpc[1], bpc[0]), geom::sub(bpc[3], bpc[2]));
    let y = geom::cross(plane.normal, x);
    let xn = normalize(x);
    let zn = normalize(geom::cross(xn, y));
    let yn = geom::cross(zn, xn);
    let row = |a: Vec3| [a[0], a[1], a[2], -geom::dot(a, c)];
    let base = [row(xn), row(yn), row(zn), [0.0, 0.0, 0.0, 1.0]];
    let inverse = [[xn[0], yn[0], zn[0], c[0]], [xn[1], yn[1], zn[1], c[1]], [xn[2], yn[2], zn[2], c[2]], [0.0, 0.0, 0.0, 1.0]];
    (base, inverse, bpc)
}

/// The orthographic projection of the box `(left, right, bottom, top, near, far)`, as WaterTable2 writes it.
pub(crate) fn ortho(l: f64, r: f64, b: f64, t: f64, n: f64, f: f64) -> Mat4 {
    let mut m = geom::IDENTITY;
    m[0][0] = 2.0 / (r - l);
    m[0][3] = -(r + l) / (r - l);
    m[1][1] = 2.0 / (t - b);
    m[1][3] = -(t + b) / (t - b);
    m[2][2] = -2.0 / (f - n);
    m[2][3] = -(f + n) / (f - n);
    m
}

const MARKER_VS: &str = "uniform mat4 pmv;\nin vec4 position;\nvoid main(){gl_Position=pmv*position;}\n";
const MARKER_FS: &str = "out vec4 fragColor;\nvoid main(){fragColor=vec4(0.0,0.0,1.0,0.333);}\n";

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Edges {
    Drain,
    Walls,
    CppWalls,
}

impl Edges {
    pub(super) fn shader_mode(self) -> u32 {
        match self {
            Edges::CppWalls => 0,
            Edges::Walls => 1,
            Edges::Drain => 2,
        }
    }
}

pub(super) struct MaxStepLocs {
    pub max_coord: Option<glow::UniformLocation>,
}

pub(super) struct StepLocs {
    pub step_size: Option<glow::UniformLocation>,
    pub attenuation: Option<glow::UniformLocation>,
}

pub(super) struct RkLocs {
    pub step_size: Option<glow::UniformLocation>,
    pub attenuation: Option<glow::UniformLocation>,
    pub snow_line: Option<glow::UniformLocation>,
    pub snow_melt: Option<glow::UniformLocation>,
    pub constant_precip: Option<glow::UniformLocation>,
}

struct AddLocs {
    step_size: Option<glow::UniformLocation>,
}

struct MarkerLocs {
    pmv: Option<glow::UniformLocation>,
}

pub(super) struct SharedParams {
    pub size: (usize, usize),
    pub cell_size: [f32; 2],
    pub b_max: [i32; 2],
    pub q_max: [i32; 2],
    pub theta: f32,
    pub g: f32,
    pub epsilon: f32,
    pub h_desing: f32,
    pub max_propagation_speed: [f32; 2],
    pub floor: f32,
    pub edges: Edges,
}

pub(super) fn loc(gl: &glow::Context, p: &Program, name: &str) -> Option<glow::UniformLocation> {
    unsafe { gl.get_uniform_location(p.id, name) }
}

pub(super) fn set_sampler_unit(gl: &glow::Context, p: &Program, name: &str, unit: i32) {
    if let Some(l) = loc(gl, p, name) {
        unsafe { gl.uniform_1_i32(Some(&l), unit) };
    }
}

pub(super) fn set_ivec2(gl: &glow::Context, p: &Program, name: &str, v: [i32; 2]) {
    if let Some(l) = loc(gl, p, name) {
        unsafe { gl.uniform_2_i32(Some(&l), v[0], v[1]) };
    }
}

pub(super) fn set_f32(gl: &glow::Context, p: &Program, name: &str, v: f32) {
    if let Some(l) = loc(gl, p, name) {
        unsafe { gl.uniform_1_f32(Some(&l), v) };
    }
}

pub(super) fn set_vec2(gl: &glow::Context, p: &Program, name: &str, v: [f32; 2]) {
    if let Some(l) = loc(gl, p, name) {
        unsafe { gl.uniform_2_f32_slice(Some(&l), &v) };
    }
}

fn set_mat4(gl: &glow::Context, p: &Program, name: &str, m: &Mat4) {
    if let Some(l) = loc(gl, p, name) {
        unsafe { gl.uniform_matrix_4_f32_slice(Some(&l), false, &gl::column_major(m)) };
    }
}

pub(super) fn bind_unit(gl: &glow::Context, unit: u32, tex: glow::Texture) {
    unsafe {
        gl.active_texture(glow::TEXTURE0 + unit);
        gl.bind_texture(glow::TEXTURE_RECTANGLE, Some(tex));
    }
}

pub(super) fn target1(gl: &glow::Context, fb: &Framebuffer, attachment: u32, viewport: Option<(usize, usize)>) {
    unsafe {
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fb.id));
        gl.draw_buffers(&[glow::COLOR_ATTACHMENT0 + attachment]);
        if let Some((w, h)) = viewport {
            gl.viewport(0, 0, w as i32, h as i32);
        }
    }
}

pub(super) fn target2(gl: &glow::Context, fb: &Framebuffer, a0: u32, a1: u32, viewport: Option<(usize, usize)>) {
    unsafe {
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fb.id));
        gl.draw_buffers(&[glow::COLOR_ATTACHMENT0 + a0, glow::COLOR_ATTACHMENT0 + a1]);
        if let Some((w, h)) = viewport {
            gl.viewport(0, 0, w as i32, h as i32);
        }
    }
}

pub(super) fn target3(gl: &glow::Context, fb: &Framebuffer, a0: u32, a1: u32, a2: u32, viewport: Option<(usize, usize)>) {
    unsafe {
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fb.id));
        gl.draw_buffers(&[glow::COLOR_ATTACHMENT0 + a0, glow::COLOR_ATTACHMENT0 + a1, glow::COLOR_ATTACHMENT0 + a2]);
        if let Some((w, h)) = viewport {
            gl.viewport(0, 0, w as i32, h as i32);
        }
    }
}

enum Backend {
    Reference(ReferenceBackend),
    SoaFrag(SoaFragBackend),
    Compute(ComputeBackend),
    Eco(EcoBackend),
}

impl Backend {
    fn name(&self) -> &'static str {
        match self {
            Backend::Reference(_) => "reference",
            Backend::SoaFrag(_) => "fragment",
            Backend::Compute(_) => "compute",
            Backend::Eco(_) => "eco",
        }
    }

    fn is_reference(&self) -> bool {
        matches!(self, Backend::Reference(_))
    }

    fn current_surface(&self) -> glow::Texture {
        match self {
            Backend::Reference(b) => b.current_surface(),
            Backend::SoaFrag(b) => b.current_surface(),
            Backend::Compute(b) => b.current_surface(),
            Backend::Eco(b) => b.current_surface(),
        }
    }

    fn current_momentum(&self) -> Option<glow::Texture> {
        match self {
            Backend::Reference(_) => None,
            Backend::SoaFrag(b) => Some(b.current_momentum()),
            Backend::Compute(b) => Some(b.current_momentum()),
            Backend::Eco(b) => Some(b.current_momentum()),
        }
    }
}

/// The water table: modular GPU shallow-water solver with shared bathymetry, snow, rain adders, and detail map.
pub struct Water {
    size: (usize, usize),
    base: Mat4,
    base_inverse: Mat4,
    domain_min: Vec3,
    domain_max: Vec3,
    elevation_max: f64,
    cell_size: [f32; 2],
    bathymetry_pmv: Mat4,
    texture_transform: Mat4,
    pub attenuation: f32,
    amortize_cfl: bool,
    pub snow_line: f32,
    /// Unclamped configured snow line (cm), used to skip dead snow MRT when snow cannot form.
    raw_snow_line: f64,
    pub snow_melt: f32,
    /// Added to every cell per second (`evaporationRate`, the 1 and 2 keys).
    pub water_deposit: f32,
    edges: Edges,
    clear_pending: bool,
    has_water: bool,
    has_snow: bool,
    /// True when bathymetry updated while water was sleeping, so surface_w must initialize to bCenter on wake.
    surface_needs_init: bool,
    /// True when sand depth changed since the last bathymetry render (deferred while dry & sleeping).
    bathy_dirty: bool,
    /// Consecutive dry frames reported by compute/eco backends before auto-sleeping `has_water = false`.
    dry_frames: u32,
    atten_cache: Option<(f32, f32, f32)>,
    last_stats: WaterStats,
    bathymetry: [glow::Texture; 2],
    current_bathymetry: usize,
    snow: [glow::Texture; 2],
    current_snow: usize,
    water: glow::Texture,
    detail_tex: glow::Texture,
    bathymetry_fb: Framebuffer,
    snow_fb: Framebuffer,
    water_fb: Framebuffer,
    add_prog: Program,
    add_locs: AddLocs,
    marker_prog: Program,
    marker_locs: MarkerLocs,
    quad: Mesh,
    add_vao: glow::VertexArray,
    add_vbo: glow::Buffer,
    backend: Backend,
}

impl Water {
    /// Creates the water table for the box. Selects the requested backend (`auto` picks GL 4.3+ compute when
    /// available, falling back cleanly to the GL 3.3 SoA fragment path). `--cpp-edge-walls` always uses `Reference`.
    pub fn new(gl: &glow::Context, shaders: &Path, settings: &WaterSettings, layout: &BoxLayout, elevation: (f64, f64)) -> Result<Water, String> {
        let size = settings.water_table_size;
        if size.0 < 2 || size.1 < 2 {
            return Err(format!("The water grid must be at least 2 by 2 cells, not {} by {}.", size.0, size.1));
        }
        let (base, base_inverse, bpc) = base_transform(layout);
        let bb = bpc.map(|p| geom::transform_point(&base, p));
        let domain_min = [bb[0][0].max(bb[2][0]), bb[0][1].max(bb[1][1]), elevation.0];
        let domain_max = [bb[1][0].min(bb[3][0]), bb[2][1].min(bb[3][1]), settings.rain_elevation_range.1];
        if !(domain_max[0] > domain_min[0] && domain_max[1] > domain_min[1] && domain_max[2] > domain_min[2]) {
            return Err("The box corners do not enclose an area for the water.".into());
        }
        let cell_size = [((domain_max[0] - domain_min[0]) / size.0 as f64) as f32, ((domain_max[1] - domain_min[1]) / size.1 as f64) as f32];

        let (hw, hh) = ((cell_size[0] / 2.0) as f64, (cell_size[1] / 2.0) as f64);
        let (dmin, dmax) = (domain_min, domain_max);
        let bathymetry_pmv = geom::mul(&ortho(dmin[0] + hw, dmax[0] - hw, dmin[1] + hh, dmax[1] - hh, -dmax[2], -dmin[2]), &base);
        let add_pmv = geom::mul(&ortho(dmin[0], dmax[0], dmin[1], dmax[1], -dmax[2] * 5.0, -dmin[2]), &base);
        let mut wt = geom::IDENTITY;
        wt[0][0] = size.0 as f64 / (dmax[0] - dmin[0]);
        wt[0][3] = wt[0][0] * -dmin[0];
        wt[1][1] = size.1 as f64 / (dmax[1] - dmin[1]);
        wt[1][3] = wt[1][1] * -dmin[1];
        let texture_transform = geom::mul(&wt, &base);

        let max_propagation_speed = if settings.water_min_time_step > 0.0 {
            cell_size.map(|c| c / (2.0 * settings.water_min_time_step))
        } else {
            [1.0e10; 2]
        };

        let edges = match (settings.water_edge_walls, settings.cpp_edge_walls) {
            (false, _) => Edges::Drain,
            (true, false) => Edges::Walls,
            (true, true) => Edges::CppWalls,
        };
        let theta = 1.3f32;
        let g = 9.81f32;
        let max_size = cell_size[0].max(cell_size[1]).max(1.0);
        let epsilon = 0.01 * max_size;
        let h_desing = epsilon.sqrt().sqrt() * 1.0001;

        let (w, h) = size;
        let floor = domain_min[2] as f32;
        let shared = SharedParams {
            size,
            cell_size,
            b_max: [(w - 2) as i32, (h - 2) as i32],
            q_max: [(w - 1) as i32, (h - 1) as i32],
            theta,
            g,
            epsilon,
            h_desing,
            max_propagation_speed,
            floor,
            edges,
        };

        let tex = |internal: u32, tw: usize, th: usize, format: u32, fill: &[f32]| {
            let data: Vec<f32> = fill.iter().copied().cycle().take(tw * th * fill.len()).collect();
            gl::rect_texture(gl, internal, tw, th, format, glow::FLOAT, Some(gl::bytes_of(&data)))
        };
        let bathymetry = [tex(glow::R32F, w - 1, h - 1, glow::RED, &[floor])?, tex(glow::R32F, w - 1, h - 1, glow::RED, &[floor])?];
        let snow = [tex(glow::R32F, w, h, glow::RED, &[0.0])?, tex(glow::R32F, w, h, glow::RED, &[0.0])?];
        let water = tex(glow::R32F, w, h, glow::RED, &[0.0])?;
        let detail_tex = detail::create_texture(gl)?;

        let bathymetry_fb = Framebuffer::new(gl, &bathymetry, None)?;
        let snow_fb = Framebuffer::new(gl, &snow, None)?;
        let water_fb = Framebuffer::new(gl, &[water], None)?;

        let pass_vs = format!(
            "in vec2 position;\nvoid main(){{gl_Position=vec4(position.x*{}-1.0,position.y*{}-1.0,0.0,1.0);}}\n",
            2.0 / w as f64,
            2.0 / h as f64
        );

        let add_vs = gl::shader_source(shaders, "Water2WaterAddShader.vs")?;
        let add_fs = gl::shader_source(shaders, "Water2WaterAddShader.fs")?;
        let add_prog = Program::new(gl, "Water2WaterAddShader", &[gl::GLSL_VERSION, &add_vs], &[gl::GLSL_VERSION, &add_fs])?;
        add_prog.bind(gl);
        set_mat4(gl, &add_prog, "pmv", &add_pmv);
        let add_locs = AddLocs { step_size: loc(gl, &add_prog, "stepSize") };

        let marker_prog = Program::new(gl, "PointerMarker", &[gl::GLSL_VERSION, MARKER_VS], &[gl::GLSL_VERSION, MARKER_FS])?;
        let marker_locs = MarkerLocs { pmv: loc(gl, &marker_prog, "pmv") };

        let (wf, hf) = (w as f32, h as f32);
        let quad = Mesh::new(gl, &[0.0, 0.0, wf, 0.0, wf, hf, 0.0, hf], None)?;
        let (add_vao, add_vbo) = unsafe {
            let vao = gl.create_vertex_array()?;
            let vbo = gl.create_buffer()?;
            gl.bind_vertex_array(Some(vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, 16, 0);
            gl.enable_vertex_attrib_array(1);
            gl.vertex_attrib_pointer_f32(1, 1, glow::FLOAT, false, 16, 12);
            gl.buffer_data_size(glow::ARRAY_BUFFER, (MAX_ADD_VERTICES * std::mem::size_of::<AddVertex>()) as i32, glow::STREAM_DRAW);
            gl.bind_vertex_array(None);
            (vao, vbo)
        };

        let solver = if settings.cpp_edge_walls { WaterSolver::Reference } else { settings.water_solver };
        let has_compute = gl::supports_compute(gl);
        let backend = match solver {
            WaterSolver::Reference => Backend::Reference(ReferenceBackend::new(gl, shaders, &pass_vs, &shared, snow)?),
            WaterSolver::Eco => Backend::Eco(EcoBackend::new(gl, shaders, &pass_vs, &shared, snow)?),
            WaterSolver::Fragment => Backend::SoaFrag(SoaFragBackend::new(gl, shaders, &pass_vs, &shared, snow)?),
            WaterSolver::Compute | WaterSolver::Auto => {
                if has_compute {
                    match ComputeBackend::new(gl, shaders, &shared) {
                        Ok(c) => Backend::Compute(c),
                        Err(e) => {
                            crate::log::warn(&format!("Water compute backend unavailable ({e}); falling back to SoA fragment solver."));
                            Backend::SoaFrag(SoaFragBackend::new(gl, shaders, &pass_vs, &shared, snow)?)
                        }
                    }
                } else {
                    if solver == WaterSolver::Compute {
                        let (maj, min) = gl::gl_version(gl);
                        crate::log::warn(&format!("waterSolver=compute needs OpenGL 4.3+ (have {maj}.{min}); using SoA fragment solver."));
                    }
                    Backend::SoaFrag(SoaFragBackend::new(gl, shaders, &pass_vs, &shared, snow)?)
                }
            }
        };
        crate::log::info(&format!("Water solver: {} ({}x{})", backend.name(), w, h));
        unsafe { gl.use_program(None) };

        let last_stats = WaterStats {
            backend: backend.name(),
            total_tiles: match &backend {
                Backend::Compute(c) => c.total_tiles(),
                _ => 0,
            },
            sleeping: true,
            ..WaterStats::default()
        };

        Ok(Water {
            size,
            base,
            base_inverse,
            domain_min,
            domain_max,
            elevation_max: elevation.1,
            cell_size,
            bathymetry_pmv,
            texture_transform,
            attenuation: 127.0 / 128.0,
            amortize_cfl: settings.water_amortize_cfl,
            snow_line: clamp(settings.snow_line, elevation.0, elevation.1) as f32,
            raw_snow_line: settings.snow_line,
            snow_melt: settings.snow_melt as f32,
            water_deposit: settings.evaporation_rate as f32,
            edges,
            clear_pending: false,
            has_water: false,
            has_snow: false,
            surface_needs_init: !backend.is_reference(),
            bathy_dirty: true,
            dry_frames: 0,
            atten_cache: None,
            last_stats,
            bathymetry,
            current_bathymetry: 0,
            snow,
            current_snow: 0,
            water,
            detail_tex,
            bathymetry_fb,
            snow_fb,
            water_fb,
            add_prog,
            add_locs,
            marker_prog,
            marker_locs,
            quad,
            add_vao,
            add_vbo,
            backend,
        })
    }

    /// Updates snow line from a live `set snowLine` command, tracking whether snow can physically form.
    pub fn set_snow_line(&mut self, raw: f64, range: (f64, f64)) {
        self.raw_snow_line = raw;
        self.snow_line = clamp(raw, range.0, range.1) as f32;
    }

    fn snow_possible(&self) -> bool {
        // Default snowLine (1000 cm) sits far above elevation_max (~25 cm): smoothstep(snowLine-0.25, ...) is identically 0.
        self.raw_snow_line < self.elevation_max + 0.25
    }

    pub fn backend_name(&self) -> &'static str {
        self.backend.name()
    }

    pub fn stats(&self) -> WaterStats {
        self.last_stats
    }

    /// Releases GL objects owned by `Water`.
    pub fn delete(mut self, gl: &glow::Context) {
        match &mut self.backend {
            Backend::Reference(b) => b.delete(gl),
            Backend::SoaFrag(b) => b.delete(gl),
            Backend::Compute(b) => b.delete(gl),
            Backend::Eco(b) => b.delete(gl),
        }
        self.add_prog.delete(gl);
        self.marker_prog.delete(gl);
        self.bathymetry_fb.delete(gl);
        self.snow_fb.delete(gl);
        self.water_fb.delete(gl);
        unsafe {
            for t in self.bathymetry.into_iter().chain(self.snow).chain([self.water, self.detail_tex]) {
                gl.delete_texture(t);
            }
            gl.delete_buffer(self.add_vbo);
            gl.delete_vertex_array(self.add_vao);
        }
        self.quad.delete(gl);
    }

    pub fn size(&self) -> (usize, usize) {
        self.size
    }

    /// Empties the water before the next step or picture (requestClearWater).
    pub fn request_clear(&mut self) {
        self.clear_pending = true;
    }

    fn clear_snow(&mut self, gl: &glow::Context) {
        for i in 0..2u32 {
            target1(gl, &self.snow_fb, i, Some(self.size));
            unsafe { gl.clear_buffer_f32_slice(glow::COLOR, 0, &[0.0, 0.0, 0.0, 0.0]) };
        }
        self.current_snow = 0;
        self.has_snow = false;
    }

    fn apply_pending_clear(&mut self, gl: &glow::Context) {
        if !self.clear_pending {
            return;
        }
        let bathy = self.bathymetry[self.current_bathymetry];
        match &mut self.backend {
            Backend::Reference(b) => {
                b.clear(gl, self.domain_min[2] as f32);
                // Conservative: reference clears to domain_min[2], matching original C++ WaterTable2.
                self.has_water = true;
            }
            Backend::SoaFrag(b) => {
                b.init_dry(gl, bathy, self.quad.vao);
                self.clear_snow(gl);
                self.has_water = false;
                self.surface_needs_init = false;
            }
            Backend::Compute(b) => {
                b.init_dry(gl, bathy);
                self.clear_snow(gl);
                self.has_water = false;
                self.surface_needs_init = false;
            }
            Backend::Eco(b) => {
                b.init_dry(gl, bathy, self.quad.vao);
                self.clear_snow(gl);
                self.has_water = false;
                self.surface_needs_init = false;
            }
        }
        self.dry_frames = 0;
        self.clear_pending = false;
        unsafe { gl.bind_framebuffer(glow::FRAMEBUFFER, None) };
    }

    fn ensure_surface_initialized(&mut self, gl: &glow::Context) {
        if !self.surface_needs_init {
            return;
        }
        let bathy = self.bathymetry[self.current_bathymetry];
        match &mut self.backend {
            Backend::Reference(_) => {}
            Backend::SoaFrag(b) => b.init_dry(gl, bathy, self.quad.vao),
            Backend::Compute(b) => b.init_dry(gl, bathy),
            Backend::Eco(b) => b.init_dry(gl, bathy, self.quad.vao),
        }
        self.surface_needs_init = false;
    }

    /// Renders any deferred bathymetry update (needed before remote 3D readback or waking water from dry sleep).
    pub fn ensure_bathymetry(&mut self, gl: &glow::Context, terrain: &Terrain) {
        if self.bathy_dirty {
            self.update_bathymetry(gl, terrain);
        }
    }

    /// Renders the sand into a new bathymetry grid and moves the water surface with the ground (updateBathymetry).
    pub fn update_bathymetry(&mut self, gl: &glow::Context, terrain: &Terrain) {
        let (old_b, new_b) = (self.current_bathymetry, 1 - self.current_bathymetry);
        target1(gl, &self.bathymetry_fb, new_b as u32, Some((self.size.0 - 1, self.size.1 - 1)));
        unsafe { gl.clear_buffer_f32_slice(glow::COLOR, 0, &[self.domain_min[2] as f32, 0.0, 0.0, 1.0]) };
        terrain.draw_elevation(gl, &self.bathymetry_pmv);
        let old_tex = self.bathymetry[old_b];
        let new_tex = self.bathymetry[new_b];
        self.current_bathymetry = new_b;

        if self.backend.is_reference() {
            if let Backend::Reference(b) = &mut self.backend {
                b.update_bathymetry(gl, old_tex, new_tex, self.quad.vao);
            }
        } else if (!self.has_water && !self.has_snow) || self.surface_needs_init {
            // Grid is dry or awaiting initial dry-fill against the latest bathymetry: no delta needed.
            self.surface_needs_init = true;
        } else {
            match &mut self.backend {
                Backend::Reference(_) => unreachable!(),
                Backend::SoaFrag(b) => b.update_bathymetry(gl, old_tex, new_tex, self.quad.vao),
                Backend::Compute(b) => b.update_bathymetry(gl, old_tex, new_tex),
                Backend::Eco(b) => b.update_bathymetry(gl, old_tex, new_tex, self.quad.vao),
            }
        }
        self.bathy_dirty = false;
        Self::done(gl);
    }

    fn axis(&self, i: usize) -> Vec3 {
        [self.base[i][0], self.base[i][1], self.base[i][2]]
    }

    unsafe fn draw_vertices(&self, gl: &glow::Context, vertices: &[AddVertex], draws: &[(u32, i32, i32)]) {
        let bytes = std::slice::from_raw_parts(vertices.as_ptr().cast::<u8>(), std::mem::size_of_val(vertices));
        gl.bind_vertex_array(Some(self.add_vao));
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.add_vbo));
        gl.buffer_data_size(glow::ARRAY_BUFFER, (MAX_ADD_VERTICES * std::mem::size_of::<AddVertex>()) as i32, glow::STREAM_DRAW);
        gl.buffer_sub_data_u8_slice(glow::ARRAY_BUFFER, 0, bytes);
        for &(mode, first, count) in draws {
            gl.draw_arrays(mode, first, count);
        }
        gl.bind_vertex_array(None);
    }

    fn done(gl: &glow::Context) {
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            gl.active_texture(glow::TEXTURE0);
        }
    }

    /// One frame of water: updates bathymetry if sand changed, skips work when dry/sleeping, then advances up to
    /// `total` simulated seconds in at most `max_steps` sub-steps. `sync_cfl` forces synchronous CFL readback for
    /// deterministic `--fixed-step` runs; live interactive runs use non-blocking async CFL to eliminate GPU stalls.
    #[allow(clippy::too_many_arguments)]
    pub fn run_frame(
        &mut self,
        gl: &glow::Context,
        terrain: &Terrain,
        sand_changed: bool,
        total: f32,
        max_steps: u32,
        adders: &Adders,
        sync_cfl: bool,
    ) {
        if sand_changed {
            self.bathy_dirty = true;
        }
        if self.backend.is_reference() {
            self.ensure_bathymetry(gl, terrain);
            self.apply_pending_clear(gl);
        }

        let positive_input = self.water_deposit > 0.0 || adders.global > 0.0 || adders.rain.as_ref().is_some_and(|r| r.strength > 0.0);
        if positive_input {
            self.has_water = true;
            self.dry_frames = 0;
            if self.backend.is_reference() || self.snow_possible() {
                self.has_snow = true;
            }
        }
        if !self.has_water && !self.has_snow {
            if self.clear_pending {
                self.clear_pending = false;
                self.surface_needs_init = true;
            }
            self.last_stats = WaterStats {
                backend: self.backend.name(),
                steps: 0,
                active_tiles: 0,
                total_tiles: self.last_stats.total_tiles,
                sleeping: true,
            };
            Self::done(gl);
            return;
        }
        self.ensure_bathymetry(gl, terrain);
        self.apply_pending_clear(gl);
        self.ensure_surface_initialized(gl);

        let culling = adders.rain.is_some() && unsafe { gl.is_enabled(glow::CULL_FACE) };
        let bathy = self.bathymetry[self.current_bathymetry];
        let snow = self.snow;
        let water_tex = self.water;
        let quad_vao = self.quad.vao;
        let amortize_cfl = self.amortize_cfl;
        let edges = self.edges;
        let has_snow = self.has_snow;
        let water_deposit = self.water_deposit;
        let snow_line = self.snow_line;
        let snow_melt = self.snow_melt;
        let base_attenuation = self.attenuation;

        // Pre-bind helper closures without fighting borrow checker over `self.backend`.
        let mut atten_cache = self.atten_cache;
        let mut atten_fn = |step: f32| -> f32 {
            if let Some((base, s, val)) = atten_cache {
                if base == base_attenuation && s == step {
                    return val;
                }
            }
            let val = base_attenuation.powf(step);
            atten_cache = Some((base_attenuation, step, val));
            val
        };

        // Snapshot geometry needed by `draw_adders` so we can borrow `&mut self.backend` cleanly.
        let domain_min = self.domain_min;
        let domain_max = self.domain_max;
        let base_inverse = self.base_inverse;
        let axis_x = self.axis(0);
        let axis_y = self.axis(1);
        let cell_size = self.cell_size;
        let add_prog_id = self.add_prog.id;
        let add_step_loc = self.add_locs.step_size.clone();
        let add_vao = self.add_vao;
        let add_vbo = self.add_vbo;
        let draw_adders_fn = |gl: &glow::Context, step: f32, adders: &Adders, culling: bool| {
            let mut vertices: [AddVertex; MAX_ADD_VERTICES] = [[0.0; 4]; MAX_ADD_VERTICES];
            let mut len = 0usize;
            let mut draws: [(u32, i32, i32); 3] = [(0, 0, 0); 3];
            let mut ndraws = 0usize;
            if adders.global != 0.0 {
                let (a, b) = (domain_min, domain_max);
                for (x, y) in [(a[0], a[1]), (b[0], a[1]), (b[0], b[1]), (a[0], b[1])] {
                    let p = geom::transform_point(&base_inverse, [x, y, 0.0]);
                    vertices[len] = [p[0] as f32, p[1] as f32, p[2] as f32, adders.global];
                    len += 1;
                }
                draws[ndraws] = (glow::TRIANGLE_FAN, 0, 4);
                ndraws += 1;
            }
            if let Some(rain) = &adders.rain {
                let (poly_len, strip_len) = write_rain_disc(rain, axis_x, axis_y, cell_size, &mut vertices[len..]);
                draws[ndraws] = (glow::TRIANGLE_FAN, len as i32, poly_len as i32);
                ndraws += 1;
                len += poly_len;
                draws[ndraws] = (glow::TRIANGLE_STRIP, len as i32, strip_len as i32);
                ndraws += 1;
                len += strip_len;
            }
            if ndraws == 0 {
                return;
            }
            unsafe {
                gl.use_program(Some(add_prog_id));
                gl.uniform_1_f32(add_step_loc.as_ref(), step);
                if culling {
                    gl.disable(glow::CULL_FACE);
                }
                gl.enable(glow::BLEND);
                gl.blend_func(glow::ONE, glow::ONE);
                let bytes = std::slice::from_raw_parts(vertices[..len].as_ptr().cast::<u8>(), len * std::mem::size_of::<AddVertex>());
                gl.bind_vertex_array(Some(add_vao));
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(add_vbo));
                gl.buffer_data_size(glow::ARRAY_BUFFER, (MAX_ADD_VERTICES * std::mem::size_of::<AddVertex>()) as i32, glow::STREAM_DRAW);
                gl.buffer_sub_data_u8_slice(glow::ARRAY_BUFFER, 0, bytes);
                for &(mode, first, count) in &draws[..ndraws] {
                    gl.draw_arrays(mode, first, count);
                }
                gl.bind_vertex_array(None);
                gl.disable(glow::BLEND);
                if culling {
                    gl.enable(glow::CULL_FACE);
                }
            }
        };

        let rain_tile_bounds = match &adders.rain {
            Some(r) if r.strength > 0.0 => {
                let bp = geom::transform_point(&self.base, r.center);
                let diag = (self.cell_size[0] * self.cell_size[0] + self.cell_size[1] * self.cell_size[1]).sqrt() as f64;
                let pad = r.radius + diag * 2.0;
                let cx = (bp[0] - self.domain_min[0]) / self.cell_size[0] as f64;
                let cy = (bp[1] - self.domain_min[1]) / self.cell_size[1] as f64;
                let rx = pad / self.cell_size[0] as f64;
                let ry = pad / self.cell_size[1] as f64;
                [
                    ((cx - rx).floor() as i32).div_euclid(16) - 1,
                    ((cy - ry).floor() as i32).div_euclid(16) - 1,
                    ((cx + rx).ceil() as i32).div_euclid(16) + 1,
                    ((cy + ry).ceil() as i32).div_euclid(16) + 1,
                ]
            }
            _ => [-1, -1, -1, -1],
        };

        let mut cur_snow = self.current_snow;
        let steps = match &mut self.backend {
            Backend::Reference(b) => b.run_frame(
                gl,
                bathy,
                snow,
                &mut cur_snow,
                water_tex,
                &self.water_fb,
                quad_vao,
                total,
                max_steps,
                amortize_cfl,
                edges,
                has_snow,
                water_deposit,
                snow_line,
                snow_melt,
                adders,
                culling,
                &mut atten_fn,
                draw_adders_fn,
            ),
            Backend::SoaFrag(b) => b.run_frame(
                gl,
                bathy,
                snow,
                &mut cur_snow,
                water_tex,
                &self.water_fb,
                quad_vao,
                total,
                max_steps,
                amortize_cfl,
                sync_cfl,
                has_snow,
                water_deposit,
                snow_line,
                snow_melt,
                adders,
                culling,
                &mut atten_fn,
                draw_adders_fn,
            ),
            Backend::Compute(b) => b.run_frame(
                gl,
                bathy,
                snow,
                &mut cur_snow,
                water_tex,
                &self.water_fb,
                total,
                max_steps,
                amortize_cfl,
                sync_cfl,
                has_snow,
                base_attenuation,
                water_deposit,
                snow_line,
                snow_melt,
                adders,
                rain_tile_bounds,
                culling,
                draw_adders_fn,
            ),
            Backend::Eco(b) => b.run_frame(
                gl,
                bathy,
                snow,
                &mut cur_snow,
                water_tex,
                &self.water_fb,
                quad_vao,
                total,
                max_steps,
                sync_cfl,
                has_snow,
                water_deposit,
                snow_line,
                snow_melt,
                adders,
                culling,
                &mut atten_fn,
                draw_adders_fn,
            ),
        };
        self.current_snow = cur_snow;
        self.atten_cache = atten_cache;

        // Auto-sleep when the entire box has drained dry with no positive input (compute & eco report wetness for free).
        let any_wet_now = match &self.backend {
            Backend::Compute(b) => b.last_any_wet,
            Backend::Eco(b) => b.last_max_h > 1.0e-5,
            _ => true,
        };
        if !self.backend.is_reference() && !any_wet_now && !positive_input && adders.rain.is_none() && !self.has_snow {
            self.dry_frames += 1;
            let threshold = if sync_cfl { 2 } else { 4 };
            if self.dry_frames >= threshold {
                self.has_water = false;
                self.surface_needs_init = true;
                self.dry_frames = 0;
            }
        } else {
            self.dry_frames = 0;
        }

        let (active_tiles, total_tiles) = match &self.backend {
            Backend::Compute(b) => (b.last_active_tiles, b.total_tiles()),
            _ => (0, 0),
        };
        self.last_stats = WaterStats { backend: self.backend.name(), steps, active_tiles, total_tiles, sleeping: !self.has_water && !self.has_snow };

        Self::done(gl);
    }

    /// The current water surface, optional SoA momentum, and bathymetry grids, for animation layers.
    pub fn grids(&self) -> (glow::Texture, Option<glow::Texture>, glow::Texture) {
        (self.backend.current_surface(), self.backend.current_momentum(), self.bathymetry[self.current_bathymetry])
    }

    /// Cell dimensions in cm, for remote 3D streaming metadata.
    pub fn cell_size(&self) -> [f32; 2] {
        self.cell_size
    }

    pub fn has_water(&self) -> bool {
        self.has_water
    }

    pub fn has_snow(&self) -> bool {
        self.has_snow
    }

    /// True when the surface shader should bind water textures (`Reference` always binds for G1 parity;
    /// optimized solvers skip all water surface sampling when the box is dry!).
    pub fn should_render_surface(&self) -> bool {
        self.backend.is_reference() || self.has_water || self.has_snow
    }

    /// Current `(bathymetry, surface, snow)` rectangle textures for remote 3D streaming readback.
    pub fn textures(&self) -> (glow::Texture, glow::Texture, glow::Texture) {
        (self.bathymetry[self.current_bathymetry], self.backend.current_surface(), self.snow[self.current_snow])
    }

    /// Converts a grid-space `(x, y)` coordinate (cm from the domain's lower-left corner) onto the camera-space base plane.
    pub fn grid_to_camera(&self, xy: [f32; 2]) -> Vec3 {
        geom::transform_point(&self.base_inverse, [self.domain_min[0] + xy[0] as f64, self.domain_min[1] + xy[1] as f64, 0.0])
    }

    /// What the surface shader needs to colour wet sand (SurfaceRenderer's water uniforms).
    pub fn look(&mut self, gl: &glow::Context, opacity: f32, animation_time: f32, mode: WaterLookMode) -> WaterLook {
        self.apply_pending_clear(gl);
        let b = self.bathymetry[self.current_bathymetry];
        let s = self.snow[self.current_snow];
        let q = self.backend.current_surface();
        let m = self.backend.current_momentum();
        let effective_mode = if self.edges == Edges::CppWalls { WaterLookMode::Classic } else { mode };
        WaterLook {
            transform: self.texture_transform,
            bathymetry: b,
            snow: s,
            quantity: q,
            momentum: m,
            detail: self.detail_tex,
            has_snow: self.backend.is_reference() || self.has_snow,
            realistic: effective_mode == WaterLookMode::Realistic,
            cell_size: self.cell_size,
            opacity,
            animation_time,
            color: [0.0, 0.0, 1.0],
            reflection_color: [1.0, 1.0, 1.0],
        }
    }

    /// The water surface height of every cell, row 0 first (readQuantityTexture with GL_RED).
    pub fn read_levels(&mut self, gl: &glow::Context) -> Vec<f32> {
        self.apply_pending_clear(gl);
        self.ensure_surface_initialized(gl);
        gl::read_texture(gl, self.backend.current_surface(), self.size.0, self.size.1, glow::RED, 1)
    }

    /// Draws a translucent blue disc of the given radius flat on the base plane around `center`, over the picture:
    /// the marker under the pointer while rain or drying is held.
    pub fn draw_marker(&self, gl: &glow::Context, pmv: &Mat4, center: Vec3, radius: f64) {
        let mut vertices: [AddVertex; RAIN_POLYGON_LEN + RAIN_STRIP_LEN] = [[0.0; 4]; RAIN_POLYGON_LEN + RAIN_STRIP_LEN];
        let (poly_len, _) = write_rain_disc(&Rain { center, radius, strength: 0.0 }, self.axis(0), self.axis(1), [0.0; 2], &mut vertices);
        self.marker_prog.bind(gl);
        unsafe {
            gl.uniform_matrix_4_f32_slice(self.marker_locs.pmv.as_ref(), false, &gl::column_major(pmv));
            let (depth, culling) = (gl.is_enabled(glow::DEPTH_TEST), gl.is_enabled(glow::CULL_FACE));
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::CULL_FACE);
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
            self.draw_vertices(gl, &vertices[..poly_len], &[(glow::TRIANGLE_FAN, 0, poly_len as i32)]);
            gl.disable(glow::BLEND);
            if depth {
                gl.enable(glow::DEPTH_TEST);
            }
            if culling {
                gl.enable(glow::CULL_FACE);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_rate_is_held_within_3() {
        assert_eq!(add_rate(0.0, 0.8), 0.8);
        assert_eq!(add_rate(2.5, 0.8), 3.0);
        assert_eq!(add_rate(-2.5, -0.8), -3.0);
        assert_eq!(add_rate(0.8, -0.8), 0.0);
    }

    #[test]
    fn rain_disc_has_a_soft_edge() {
        let rain = Rain { center: [1.0, 2.0, -100.0], radius: 5.0, strength: 0.25 };
        let (polygon, strip) = rain_disc(&rain, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.15, 0.2]);
        assert_eq!(polygon.len(), 32);
        assert_eq!(strip.len(), 66);
        assert!(polygon.iter().all(|v| v[3] == 0.25 && ((v[0] - 1.0).hypot(v[1] - 2.0) - 4.75).abs() < 1e-5 && v[2] == -100.0));
        assert_eq!(strip[0], [6.25, 2.0, -100.0, 0.0]);
        assert_eq!(strip[1], [5.75, 2.0, -100.0, 0.25]);
        assert_eq!(strip[64..], strip[..2]);
        assert!(strip.chunks(2).all(|p| p[0][3] == 0.0 && p[1][3] == 0.25));
        let (small, _) = rain_disc(&Rain { radius: 0.1, ..rain }, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.15, 0.2]);
        assert!(small.iter().all(|v| v[0] == 1.0 && v[1] == 2.0));
    }

    #[test]
    fn pointer_hits_the_base_plane() {
        let layout = BoxLayout::parse("(0, 0, 1), -100\n(-50, -40, -100)\n(50, -40, -100)\n(-50, 40, -100)\n(50, 40, -100)\n").unwrap();
        let m = crate::app::top_down_view(&layout, (-10.0, 20.0), 1.25);
        let centre = pointer_on_plane(&m, &layout.base_plane, (1000, 800), (500.0, 400.0)).unwrap();
        assert!(geom::dist(centre, [0.0, 0.0, -100.0]) < 1e-9, "{centre:?}");
        let corner = pointer_on_plane(&m, &layout.base_plane, (1000, 800), (1000.0, 0.0)).unwrap();
        assert!(geom::dist(corner, [50.0, 40.0, -100.0]) < 1e-9, "{corner:?}");
    }

    #[test]
    fn base_transform_puts_the_box_upright() {
        let layout = BoxLayout::parse("(0, 0.6, 0.8), -100\n(-50, -40, -100)\n(50, -40, -100)\n(-50, 40, -100)\n(50, 40, -100)\n").unwrap();
        let (base, inverse, bpc) = base_transform(&layout);
        let p = geom::mul(&base, &inverse);
        for i in 0..4 {
            for j in 0..4 {
                assert!((p[i][j] - geom::IDENTITY[i][j]).abs() < 1e-12);
            }
        }
        for c in bpc {
            let b = geom::transform_point(&base, c);
            assert!(b[2].abs() < 1e-9 && (b[0].abs() - 50.0).abs() < 1e-9, "{b:?}");
        }
    }
}
