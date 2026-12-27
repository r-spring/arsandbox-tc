// AR Sandbox TC: the water simulation (shallow water flowing over the sand, run on the graphics card).
// Copyright (C) 2026 the AR Sandbox TC authors. Based on WaterTable2.cpp, Sandbox.cpp, GlobalWaterTool.cpp and
// LocalWaterTool.cpp of the AR Sandbox by Oliver Kreylos.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use crate::boxlayout::BoxLayout;
use crate::geom::{self, Mat4, Plane, Vec3};
use crate::gl::{self, glow, Framebuffer, Mesh, Program};
use crate::terrain::{Terrain, WaterLook};
use glow::HasContext;
use std::path::Path;

/// The water's share of the settings (`settings::Settings`, names and defaults there), taken at start. Lengths are
/// in cm.
#[derive(Clone, Debug)]
pub struct WaterSettings {
    pub water_table_size: (usize, usize),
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

/// One vertex for the water-adding shader: camera-space position and the water amount.
type AddVertex = [f32; 4];

const RAIN_SEGMENTS: usize = 32;
const RAIN_POLYGON_LEN: usize = RAIN_SEGMENTS;
const RAIN_STRIP_LEN: usize = RAIN_SEGMENTS * 2 + 2;
/// Maximum vertices emitted for global quad (4) + rain polygon (32) + rain soft-edge strip (66).
const MAX_ADD_VERTICES: usize = 4 + RAIN_POLYGON_LEN + RAIN_STRIP_LEN;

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
// shortcut: built as an orthonormal matrix, not through Vrui's quaternion; equal to rounding (exact for an axis-aligned
// box), upgrade if a tilted box must match the C++ program bit for bit.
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

/// The box edge. `CppWalls` runs no boundary pass, as the C++ program does with edge walls: the edge cells' clamped
/// copies are then an open boundary and water crosses the edge at the edge cell's momentum (+3.0% of the water in
/// 1,000 sub-steps on maui). `Walls` zeroes the edge cells' momentum instead, which keeps it within 0.003%.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Edges {
    /// Dries the outermost cells (`waterEdgeWalls = false`).
    Drain,
    Walls,
    CppWalls,
}

impl Edges {
    fn shader_mode(self) -> u32 {
        match self {
            Edges::CppWalls => 0,
            Edges::Walls => 1,
            Edges::Drain => 2,
        }
    }
}

/// Cached uniform locations for each simulation program (looked up once at link time).
struct MaxStepLocs {
    max_coord: Option<glow::UniformLocation>,
}

struct StepLocs {
    step_size: Option<glow::UniformLocation>,
    attenuation: Option<glow::UniformLocation>,
}

struct RkLocs {
    step_size: Option<glow::UniformLocation>,
    attenuation: Option<glow::UniformLocation>,
    snow_line: Option<glow::UniformLocation>,
    snow_melt: Option<glow::UniformLocation>,
    constant_precip: Option<glow::UniformLocation>,
}

struct AddLocs {
    step_size: Option<glow::UniformLocation>,
}

struct MarkerLocs {
    pmv: Option<glow::UniformLocation>,
}

struct Programs {
    bathymetry: Program,
    /// Step 0 (measured): derivative with CFL step size packed in `.a`.
    derivative_measure: Program,
    /// Step 0 (measured): standalone Euler step reading `derivative`.
    euler: Program,
    euler_locs: StepLocs,
    /// Amortized sub-steps: fused derivative + Euler writing directly to `quantity[2]` (skips `derivative` texture).
    deriv_euler: Program,
    deriv_euler_locs: StepLocs,
    /// Pass 0 of 8x8 CFL reduction reading `derivative.a`.
    max_step_deriv: Program,
    max_step_deriv_locs: MaxStepLocs,
    /// Pass 1+ of 8x8 CFL reduction reading `max_step[cur].r`.
    max_step: Program,
    max_step_locs: MaxStepLocs,
    /// Fused derivative #2 + RK + edge boundary only (no snow, zero precip).
    deriv_rk_pure: Program,
    deriv_rk_pure_locs: RkLocs,
    /// Fused derivative #2 + RK + edge boundary + snow/water update from scalar `constantPrecip`.
    deriv_rk_const: Program,
    deriv_rk_const_locs: RkLocs,
    /// Fused derivative #2 + RK + edge boundary + snow/water update reading `waterSampler`.
    deriv_rk_water: Program,
    deriv_rk_water_locs: RkLocs,
    add: Program,
    add_locs: AddLocs,
    marker: Program,
    marker_locs: MarkerLocs,
}

impl Programs {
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
        self.add.delete(gl);
        self.marker.delete(gl);
    }
}

fn loc(gl: &glow::Context, p: &Program, name: &str) -> Option<glow::UniformLocation> {
    unsafe { gl.get_uniform_location(p.id, name) }
}

fn set_sampler_unit(gl: &glow::Context, p: &Program, name: &str, unit: i32) {
    if let Some(l) = loc(gl, p, name) {
        unsafe { gl.uniform_1_i32(Some(&l), unit) };
    }
}

fn set_ivec2(gl: &glow::Context, p: &Program, name: &str, v: [i32; 2]) {
    if let Some(l) = loc(gl, p, name) {
        unsafe { gl.uniform_2_i32(Some(&l), v[0], v[1]) };
    }
}

fn set_f32(gl: &glow::Context, p: &Program, name: &str, v: f32) {
    if let Some(l) = loc(gl, p, name) {
        unsafe { gl.uniform_1_f32(Some(&l), v) };
    }
}

fn set_vec2(gl: &glow::Context, p: &Program, name: &str, v: [f32; 2]) {
    if let Some(l) = loc(gl, p, name) {
        unsafe { gl.uniform_2_f32(Some(&l), v[0], v[1]) };
    }
}

fn set_mat4(gl: &glow::Context, p: &Program, name: &str, m: &Mat4) {
    if let Some(l) = loc(gl, p, name) {
        unsafe { gl.uniform_matrix_4_f32_slice(Some(&l), false, &gl::column_major(m)) };
    }
}

fn bind_unit(gl: &glow::Context, unit: u32, tex: glow::Texture) {
    unsafe {
        gl.active_texture(glow::TEXTURE0 + unit);
        gl.bind_texture(glow::TEXTURE_RECTANGLE, Some(tex));
    }
}

/// Reduction tile edge (8x8 per pass).
const REDUCE_TILE: usize = 8;
/// When reduced side lengths are at or below this threshold, finish the min-reduction on the CPU.
const REDUCE_CPU_THRESHOLD: usize = 16;

/// The water table (WaterTable2, traditional mode): the grids live in float textures and every pass is a shader.
pub struct Water {
    size: (usize, usize),
    base: Mat4,
    base_inverse: Mat4,
    domain_min: Vec3,
    domain_max: Vec3,
    cell_size: [f32; 2],
    bathymetry_pmv: Mat4,
    texture_transform: Mat4,
    pub attenuation: f32,
    max_step_size: f32,
    amortize_cfl: bool,
    pub snow_line: f32,
    pub snow_melt: f32,
    /// Added to every cell per second (`evaporationRate`, the 1 and 2 keys).
    pub water_deposit: f32,
    /// What the outermost cells do after each step.
    edges: Edges,
    clear_pending: bool,
    /// False until any positive water/snow input or `request_clear()` occurs; dry grids skip RK2 sub-steps.
    has_water: bool,
    /// False until any positive precipitation could create snow on the grid.
    has_snow: bool,
    /// Tracks whether `look()` exposed textures that `terrain.rs` may have switched to `GL_LINEAR`.
    last_look: Option<[glow::Texture; 3]>,
    /// Cached `powf(step)` result to avoid repeated `powf` across amortized sub-steps.
    atten_cache: Option<(f32, f32, f32)>,
    /// Reusable CPU buffer for reading back the tiny final CFL reduction tile (<= 16x16 floats).
    cfl_read_buf: Vec<f32>,
    // The double-buffered grids and their current slots; quantity has a third, scratch slot for the Euler step.
    bathymetry: [glow::Texture; 2],
    current_bathymetry: usize,
    snow: [glow::Texture; 2],
    current_snow: usize,
    quantity: [glow::Texture; 3],
    current_quantity: usize,
    derivative: glow::Texture,
    /// Tiny ping-pong textures for the 8x8 CFL min-reduction (sized ceil(w/8) x ceil(h/8) and ceil(prev/8)).
    max_step: [glow::Texture; 2],
    water: glow::Texture,
    bathymetry_fb: Framebuffer,
    derivative_fb: Framebuffer,
    /// Separate single-attachment FBOs because OpenGL clips rendering to the min size of all attachments.
    max_step_fb: [Framebuffer; 2],
    integration_fb: Framebuffer,
    water_fb: Framebuffer,
    programs: Programs,
    quad: Mesh,
    add_vao: glow::VertexArray,
    add_vbo: glow::Buffer,
}

impl Water {
    /// Creates the water table for the box (the WaterTable2 constructor, setElevationRange and initContext).
    /// `elevation` is the valid elevation range; the water's floor is its minimum.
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

        // calcTransformations: render the surface into the vertex-centred bathymetry grid (half a cell inside the domain),
        // render water adders into the cell-centred water grid, and map camera space to water texture space.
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
            // forceMinStepSize: limit the propagation speed so no step is shorter than the given one.
            cell_size.map(|c| c / (2.0 * settings.water_min_time_step))
        } else {
            [1.0e10; 2]
        };

        let edges = match (settings.water_edge_walls, settings.cpp_edge_walls) {
            (false, _) => Edges::Drain,
            (true, false) => Edges::Walls,
            (true, true) => Edges::CppWalls,
        };
        let exact_g1 = u32::from(edges == Edges::CppWalls);
        let edge_mode = edges.shader_mode();
        let theta = 1.3f32;
        let g = 9.81f32;
        let max_size = cell_size[0].max(cell_size[1]).max(1.0);
        let epsilon = 0.01 * max_size;
        // Slightly above epsilon^(1/4) so h >= hDesing strictly guarantees h^4 >= epsilon in f32.
        let h_desing = epsilon.sqrt().sqrt() * 1.0001;

        let (w, h) = size;
        let b_max = [(w - 2) as i32, (h - 2) as i32];
        let q_max = [(w - 1) as i32, (h - 1) as i32];
        let r0 = (w.div_ceil(REDUCE_TILE).max(1), h.div_ceil(REDUCE_TILE).max(1));
        let r1 = (r0.0.div_ceil(REDUCE_TILE).max(1), r0.1.div_ceil(REDUCE_TILE).max(1));
        let floor = domain_min[2] as f32;
        let tex = |internal: u32, tw: usize, th: usize, format: u32, fill: &[f32]| {
            let data: Vec<f32> = fill.iter().copied().cycle().take(tw * th * fill.len()).collect();
            gl::rect_texture(gl, internal, tw, th, format, glow::FLOAT, Some(gl::bytes_of(&data)))
        };
        // Three-channel grids are RGBA32F: core OpenGL does not promise that RGB32F can be drawn into.
        let bathymetry = [tex(glow::R32F, w - 1, h - 1, glow::RED, &[floor])?, tex(glow::R32F, w - 1, h - 1, glow::RED, &[floor])?];
        let snow = [tex(glow::R32F, w, h, glow::RED, &[0.0])?, tex(glow::R32F, w, h, glow::RED, &[0.0])?];
        let q0 = [floor, 0.0, 0.0, 0.0];
        let quantity = [tex(glow::RGBA32F, w, h, glow::RGBA, &q0)?, tex(glow::RGBA32F, w, h, glow::RGBA, &q0)?, tex(glow::RGBA32F, w, h, glow::RGBA, &q0)?];
        let derivative = tex(glow::RGBA32F, w, h, glow::RGBA, &[0.0; 4])?;
        let max_step = [tex(glow::R32F, r0.0, r0.1, glow::RED, &[10000.0])?, tex(glow::R32F, r1.0, r1.1, glow::RED, &[10000.0])?];
        let water = tex(glow::R32F, w, h, glow::RED, &[0.0])?;

        let bathymetry_fb = Framebuffer::new(gl, &bathymetry, None)?;
        let derivative_fb = Framebuffer::new(gl, &[derivative], None)?;
        let max_step_fb = [Framebuffer::new(gl, &[max_step[0]], None)?, Framebuffer::new(gl, &[max_step[1]], None)?];
        let integration_fb = Framebuffer::new(gl, &[quantity[0], quantity[1], quantity[2], snow[0], snow[1]], None)?;
        let water_fb = Framebuffer::new(gl, &[water], None)?;

        // The C++ program's vertex shader for whole-grid passes. Its numbers are printed in full, not with %f's six
        // decimals: those cut 2/2560 to 0.000781, and the grid's last column was never drawn. The passes read only
        // gl_FragCoord, so where every cell was covered already (640x480) the results are the same.
        let pass_vs = format!(
            "in vec2 position;\nvoid main(){{gl_Position=vec4(position.x*{}-1.0,position.y*{}-1.0,0.0,1.0);}}\n",
            2.0 / w as f64,
            2.0 / h as f64
        );
        let pass_def = |label: &str, file: &str, defines: &str| -> Result<Program, String> {
            let fs = gl::shader_source(shaders, file)?;
            Program::new(gl, label, &[gl::GLSL_VERSION, &pass_vs], &[gl::GLSL_VERSION, defines, &fs])
        };

        let bathymetry_prog = pass_def("Water2BathymetryUpdateShader", "Water2BathymetryUpdateShader.fs", "")?;
        bathymetry_prog.bind(gl);
        set_sampler_unit(gl, &bathymetry_prog, "oldBathymetrySampler", 0);
        set_sampler_unit(gl, &bathymetry_prog, "newBathymetrySampler", 1);
        set_sampler_unit(gl, &bathymetry_prog, "quantitySampler", 2);

        let deriv_src = gl::shader_source(shaders, "Water2SlopeAndFluxAndDerivativeShader.fs")?;
        let init_deriv_variant = |step_mode: u32, measure: u32, fused: u32, use_water: u32| -> Result<Program, String> {
            let defs = format!(
                "#define STEP_MODE {step_mode}\n#define MEASURE_STEP {measure}\n#define EXACT_G1 {exact_g1}\n#define EDGE_MODE {edge_mode}\n#define FUSED_UPDATE {fused}\n#define USE_WATER_TEX {use_water}\n"
            );
            let p = Program::new(gl, "Water2SlopeAndFluxAndDerivativeShader", &[gl::GLSL_VERSION, &pass_vs], &[gl::GLSL_VERSION, &defs, &deriv_src])?;
            p.bind(gl);
            set_vec2(gl, &p, "cellSize", cell_size);
            set_vec2(gl, &p, "halfCellSize", [cell_size[0] * 0.5, cell_size[1] * 0.5]);
            set_vec2(gl, &p, "invCellSize", [1.0 / cell_size[0], 1.0 / cell_size[1]]);
            set_f32(gl, &p, "theta", theta);
            set_f32(gl, &p, "halfTheta", theta * 0.5);
            set_f32(gl, &p, "g", g);
            set_f32(gl, &p, "halfG", g * 0.5);
            set_f32(gl, &p, "epsilon", epsilon);
            set_f32(gl, &p, "hDesing", h_desing);
            set_vec2(gl, &p, "maxPropagationSpeed", max_propagation_speed);
            set_ivec2(gl, &p, "bMax", b_max);
            set_ivec2(gl, &p, "qMax", q_max);
            set_sampler_unit(gl, &p, "bathymetrySampler", 0);
            set_sampler_unit(gl, &p, "quantitySampler", 1);
            if step_mode == 2 {
                set_sampler_unit(gl, &p, "quantityOrigSampler", 2);
                if fused != 0 {
                    set_sampler_unit(gl, &p, "snowSampler", 3);
                    if use_water != 0 {
                        set_sampler_unit(gl, &p, "waterSampler", 4);
                    }
                }
            }
            Ok(p)
        };
        let rk_locs_of = |p: &Program| RkLocs {
            step_size: loc(gl, p, "stepSize"),
            attenuation: loc(gl, p, "attenuation"),
            snow_line: loc(gl, p, "snowLine"),
            snow_melt: loc(gl, p, "snowMelt"),
            constant_precip: loc(gl, p, "constantPrecip"),
        };

        let derivative_measure = init_deriv_variant(0, 1, 0, 0)?;
        let deriv_euler = init_deriv_variant(1, 0, 0, 0)?;
        let deriv_euler_locs = StepLocs { step_size: loc(gl, &deriv_euler, "stepSize"), attenuation: loc(gl, &deriv_euler, "attenuation") };
        let deriv_rk_pure = init_deriv_variant(2, 0, 0, 0)?;
        let deriv_rk_pure_locs = rk_locs_of(&deriv_rk_pure);
        let deriv_rk_const = init_deriv_variant(2, 0, 1, 0)?;
        let deriv_rk_const_locs = rk_locs_of(&deriv_rk_const);
        let deriv_rk_water = init_deriv_variant(2, 0, 1, 1)?;
        let deriv_rk_water_locs = rk_locs_of(&deriv_rk_water);

        let init_max_step = |from_deriv: u32| -> Result<(Program, MaxStepLocs), String> {
            let defs = format!("#define FROM_DERIVATIVE {from_deriv}\n");
            let p = pass_def("Water2MaxStepSizeShader", "Water2MaxStepSizeShader.fs", &defs)?;
            p.bind(gl);
            set_sampler_unit(gl, &p, "maxStepSizeSampler", 0);
            let locs = MaxStepLocs { max_coord: loc(gl, &p, "maxCoord") };
            Ok((p, locs))
        };
        let (max_step_deriv, max_step_deriv_locs) = init_max_step(1)?;
        let (max_step_prog, max_step_locs) = init_max_step(0)?;

        let euler = pass_def("Water2EulerStepShader", "Water2EulerStepShader.fs", "")?;
        euler.bind(gl);
        set_sampler_unit(gl, &euler, "quantitySampler", 0);
        set_sampler_unit(gl, &euler, "derivativeSampler", 1);
        let euler_locs = StepLocs { step_size: loc(gl, &euler, "stepSize"), attenuation: loc(gl, &euler, "attenuation") };

        let add_vs = gl::shader_source(shaders, "Water2WaterAddShader.vs")?;
        let add_fs = gl::shader_source(shaders, "Water2WaterAddShader.fs")?;
        let add = Program::new(gl, "Water2WaterAddShader", &[gl::GLSL_VERSION, &add_vs], &[gl::GLSL_VERSION, &add_fs])?;
        add.bind(gl);
        set_mat4(gl, &add, "pmv", &add_pmv);
        let add_locs = AddLocs { step_size: loc(gl, &add, "stepSize") };

        let marker = Program::new(gl, "PointerMarker", &[gl::GLSL_VERSION, MARKER_VS], &[gl::GLSL_VERSION, MARKER_FS])?;
        let marker_locs = MarkerLocs { pmv: loc(gl, &marker, "pmv") };

        let programs = Programs {
            bathymetry: bathymetry_prog,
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
            add,
            add_locs,
            marker,
            marker_locs,
        };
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
        unsafe { gl.use_program(None) };
        Ok(Water {
            size,
            base,
            base_inverse,
            domain_min,
            domain_max,
            cell_size,
            bathymetry_pmv,
            texture_transform,
            attenuation: 127.0 / 128.0,
            max_step_size: 1.0,
            amortize_cfl: settings.water_amortize_cfl,
            snow_line: clamp(settings.snow_line, elevation.0, elevation.1) as f32,
            snow_melt: settings.snow_melt as f32,
            water_deposit: settings.evaporation_rate as f32,
            edges,
            clear_pending: false,
            has_water: false,
            has_snow: false,
            last_look: None,
            atten_cache: None,
            cfl_read_buf: vec![0.0; REDUCE_CPU_THRESHOLD * REDUCE_CPU_THRESHOLD],
            bathymetry,
            current_bathymetry: 0,
            snow,
            current_snow: 0,
            quantity,
            current_quantity: 0,
            derivative,
            max_step,
            water,
            bathymetry_fb,
            derivative_fb,
            max_step_fb,
            integration_fb,
            water_fb,
            programs,
            quad,
            add_vao,
            add_vbo,
        })
    }

    /// Releases GL objects owned by `Water`.
    pub fn delete(&self, gl: &glow::Context) {
        self.programs.delete(gl);
        self.bathymetry_fb.delete(gl);
        self.derivative_fb.delete(gl);
        self.max_step_fb[0].delete(gl);
        self.max_step_fb[1].delete(gl);
        self.integration_fb.delete(gl);
        self.water_fb.delete(gl);
        unsafe {
            for t in self.bathymetry.into_iter().chain(self.snow).chain(self.quantity).chain(self.max_step).chain([self.derivative, self.water]) {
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

    /// Restores `GL_NEAREST` on any textures `terrain.rs` may have flipped to `GL_LINEAR` in `look()`.
    fn restore_nearest(&mut self, gl: &glow::Context) {
        if let Some(textures) = self.last_look.take() {
            for t in textures {
                gl::set_linear(gl, t, false);
            }
        }
    }

    fn draw_quad_bound(&self, gl: &glow::Context) {
        unsafe { gl.draw_arrays(glow::TRIANGLE_FAN, 0, 4) };
    }

    fn draw_quad(&self, gl: &glow::Context) {
        unsafe {
            gl.bind_vertex_array(Some(self.quad.vao));
            gl.draw_arrays(glow::TRIANGLE_FAN, 0, 4);
            gl.bind_vertex_array(None);
        }
    }

    /// Selects a frame buffer, its single draw buffer attachment, and optionally updates the viewport.
    fn target1(gl: &glow::Context, fb: &Framebuffer, attachment: u32, viewport: Option<(usize, usize)>) {
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fb.id));
            gl.draw_buffers(&[glow::COLOR_ATTACHMENT0 + attachment]);
            if let Some((w, h)) = viewport {
                gl.viewport(0, 0, w as i32, h as i32);
            }
        }
    }

    /// Selects a frame buffer, two draw buffer attachments, and optionally updates the viewport.
    fn target2(gl: &glow::Context, fb: &Framebuffer, a0: u32, a1: u32, viewport: Option<(usize, usize)>) {
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fb.id));
            gl.draw_buffers(&[glow::COLOR_ATTACHMENT0 + a0, glow::COLOR_ATTACHMENT0 + a1]);
            if let Some((w, h)) = viewport {
                gl.viewport(0, 0, w as i32, h as i32);
            }
        }
    }

    fn attenuation_for(&mut self, step: f32) -> f32 {
        if let Some((base, s, val)) = self.atten_cache {
            if base == self.attenuation && s == step {
                return val;
            }
        }
        let val = self.attenuation.powf(step);
        self.atten_cache = Some((self.attenuation, step, val));
        val
    }

    fn apply_pending_clear(&mut self, gl: &glow::Context) {
        if !self.clear_pending {
            return;
        }
        let clear = [self.domain_min[2] as f32, 0.0, 0.0, 0.0];
        for i in 0..3 {
            Self::target1(gl, &self.integration_fb, i, Some(self.size));
            unsafe { gl.clear_buffer_f32_slice(glow::COLOR, 0, &clear) };
        }
        self.current_quantity = 0;
        self.clear_pending = false;
        // Conservative: cleared water sits at `domain_min[2]`, which could exceed bathymetry if terrain dips below it.
        self.has_water = true;
        unsafe { gl.bind_framebuffer(glow::FRAMEBUFFER, None) };
    }

    /// Renders the sand into a new bathymetry grid and moves the water surface with the ground (updateBathymetry).
    pub fn update_bathymetry(&mut self, gl: &glow::Context, terrain: &Terrain) {
        self.restore_nearest(gl);
        let (old_b, new_b) = (self.current_bathymetry, 1 - self.current_bathymetry);
        let (old_q, new_q) = (self.current_quantity, 1 - self.current_quantity);
        Self::target1(gl, &self.bathymetry_fb, new_b as u32, Some((self.size.0 - 1, self.size.1 - 1)));
        unsafe { gl.clear_buffer_f32_slice(glow::COLOR, 0, &[self.domain_min[2] as f32, 0.0, 0.0, 1.0]) };
        terrain.draw_elevation(gl, &self.bathymetry_pmv);
        Self::target1(gl, &self.integration_fb, new_q as u32, Some(self.size));
        self.programs.bathymetry.bind(gl);
        bind_unit(gl, 0, self.bathymetry[old_b]);
        bind_unit(gl, 1, self.bathymetry[new_b]);
        bind_unit(gl, 2, self.quantity[old_q]);
        self.draw_quad(gl);
        self.current_bathymetry = new_b;
        self.current_quantity = new_q;
        Self::done(gl);
    }

    /// Evaluates the temporal derivative of slot `q` (packing stepSize into `derivative.a`), reduces via 8x8 passes
    /// down to <= 16x16, reads back once, and finishes the min-reduction on the CPU.
    fn measure_derivative(&mut self, gl: &glow::Context, q: usize) -> f32 {
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.derivative_fb.id));
            gl.viewport(0, 0, self.size.0 as i32, self.size.1 as i32);
        }
        self.programs.derivative_measure.bind(gl);
        bind_unit(gl, 0, self.bathymetry[self.current_bathymetry]);
        bind_unit(gl, 1, self.quantity[q]);
        self.draw_quad_bound(gl);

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
            self.draw_quad_bound(gl);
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
        // Math::min(stepSize, maxStepSize): strict `<` also ignores any NaN safely.
        let mut best = self.max_step_size;
        for &v in slice.iter() {
            if v < best {
                best = v;
            }
        }
        best
    }

    /// One simulation step (runSimulationStep). When `force` is true (amortized sub-steps), runs in just 2 passes:
    /// fused `deriv_euler` -> fused `deriv_rk_update` (zero `derivative` texture traffic). When `force` is false,
    /// measures the CFL step size with 8x8 reduction, runs `euler`, then finishes with fused `deriv_rk_update`.
    fn step(&mut self, gl: &glow::Context, force: bool, adders: &Adders, culling: bool) -> f32 {
        self.apply_pending_clear(gl);
        let cur = self.current_quantity;
        let cb = self.current_bathymetry;
        // `quad.vao` stays bound for all full-grid passes; only `draw_adders` temporarily switches to `add_vao`.
        unsafe { gl.bind_vertex_array(Some(self.quad.vao)) };

        let step = if !force {
            let s = self.measure_derivative(gl, cur);
            let attenuation = self.attenuation_for(s);
            Self::target1(gl, &self.integration_fb, 2, Some(self.size));
            self.programs.euler.bind(gl);
            unsafe {
                gl.uniform_1_f32(self.programs.euler_locs.step_size.as_ref(), s);
                gl.uniform_1_f32(self.programs.euler_locs.attenuation.as_ref(), attenuation);
            }
            bind_unit(gl, 0, self.quantity[cur]);
            bind_unit(gl, 1, self.derivative);
            self.draw_quad_bound(gl);
            s
        } else {
            let s = self.max_step_size;
            let attenuation = self.attenuation_for(s);
            Self::target1(gl, &self.integration_fb, 2, Some(self.size));
            self.programs.deriv_euler.bind(gl);
            unsafe {
                gl.uniform_1_f32(self.programs.deriv_euler_locs.step_size.as_ref(), s);
                gl.uniform_1_f32(self.programs.deriv_euler_locs.attenuation.as_ref(), attenuation);
            }
            bind_unit(gl, 0, self.bathymetry[cb]);
            bind_unit(gl, 1, self.quantity[cur]);
            self.draw_quad_bound(gl);
            s
        };
        let attenuation = self.attenuation_for(step);

        // Prepare additive water texture only when a local rain disc is active; global rate folds into a scalar uniform.
        let has_rain_disc = adders.rain.is_some();
        let constant_precip = self.water_deposit * step + adders.global * step;
        if has_rain_disc {
            Self::target1(gl, &self.water_fb, 0, None);
            unsafe { gl.clear_buffer_f32_slice(glow::COLOR, 0, &[self.water_deposit * step, 0.0, 0.0, 0.0]) };
            self.draw_adders(gl, step, adders, culling);
            unsafe { gl.bind_vertex_array(Some(self.quad.vao)) };
        }
        let need_update = has_rain_disc || self.has_snow || constant_precip != 0.0 || self.edges == Edges::CppWalls;
        let s = self.current_snow;
        if !need_update {
            Self::target1(gl, &self.integration_fb, 1 - cur as u32, None);
            self.programs.deriv_rk_pure.bind(gl);
            unsafe {
                gl.uniform_1_f32(self.programs.deriv_rk_pure_locs.step_size.as_ref(), step);
                gl.uniform_1_f32(self.programs.deriv_rk_pure_locs.attenuation.as_ref(), attenuation);
            }
            bind_unit(gl, 0, self.bathymetry[cb]);
            bind_unit(gl, 1, self.quantity[2]);
            bind_unit(gl, 2, self.quantity[cur]);
            self.draw_quad_bound(gl);
            self.current_quantity = 1 - cur;
        } else {
            let (prog, locs) = if has_rain_disc {
                (&self.programs.deriv_rk_water, &self.programs.deriv_rk_water_locs)
            } else {
                (&self.programs.deriv_rk_const, &self.programs.deriv_rk_const_locs)
            };
            Self::target2(gl, &self.integration_fb, 1 - cur as u32, 3 + 1 - s as u32, None);
            prog.bind(gl);
            unsafe {
                gl.uniform_1_f32(locs.step_size.as_ref(), step);
                gl.uniform_1_f32(locs.attenuation.as_ref(), attenuation);
                gl.uniform_1_f32(locs.snow_line.as_ref(), self.snow_line);
                gl.uniform_1_f32(locs.snow_melt.as_ref(), self.snow_melt * step);
                if !has_rain_disc {
                    gl.uniform_1_f32(locs.constant_precip.as_ref(), constant_precip);
                }
            }
            bind_unit(gl, 0, self.bathymetry[cb]);
            bind_unit(gl, 1, self.quantity[2]);
            bind_unit(gl, 2, self.quantity[cur]);
            bind_unit(gl, 3, self.snow[s]);
            if has_rain_disc {
                bind_unit(gl, 4, self.water);
            }
            self.draw_quad_bound(gl);
            self.current_snow = 1 - s;
            self.current_quantity = 1 - cur;
        }
        unsafe { gl.bind_vertex_array(None) };
        step
    }

    /// Adds the water sources and sinks into the water grid with additive blending (step 5 of runSimulationStep).
    fn draw_adders(&self, gl: &glow::Context, step: f32, adders: &Adders, culling: bool) {
        let mut vertices: [AddVertex; MAX_ADD_VERTICES] = [[0.0; 4]; MAX_ADD_VERTICES];
        let mut len = 0usize;
        let mut draws: [(u32, i32, i32); 3] = [(0, 0, 0); 3];
        let mut ndraws = 0usize;
        if adders.global != 0.0 {
            // Sandbox::addGlobalWater: one quad over the whole domain, on the base plane.
            let (a, b) = (self.domain_min, self.domain_max);
            for (x, y) in [(a[0], a[1]), (b[0], a[1]), (b[0], b[1]), (a[0], b[1])] {
                let p = geom::transform_point(&self.base_inverse, [x, y, 0.0]);
                vertices[len] = [p[0] as f32, p[1] as f32, p[2] as f32, adders.global];
                len += 1;
            }
            draws[ndraws] = (glow::TRIANGLE_FAN, 0, 4);
            ndraws += 1;
        }
        if let Some(rain) = &adders.rain {
            let (poly_len, strip_len) = write_rain_disc(rain, self.axis(0), self.axis(1), self.cell_size, &mut vertices[len..]);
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
        self.programs.add.bind(gl);
        unsafe {
            gl.uniform_1_f32(self.programs.add_locs.step_size.as_ref(), step);
            if culling {
                gl.disable(glow::CULL_FACE);
            }
            gl.enable(glow::BLEND);
            gl.blend_func(glow::ONE, glow::ONE);
            self.draw_vertices(gl, &vertices[..len], &draws[..ndraws]);
            gl.disable(glow::BLEND);
            if culling {
                gl.enable(glow::CULL_FACE);
            }
        }
    }

    /// The water grid's x (0) or y (1) axis in camera space.
    fn axis(&self, i: usize) -> Vec3 {
        [self.base[i][0], self.base[i][1], self.base[i][2]]
    }

    unsafe fn draw_vertices(&self, gl: &glow::Context, vertices: &[AddVertex], draws: &[(u32, i32, i32)]) {
        let bytes = std::slice::from_raw_parts(vertices.as_ptr().cast::<u8>(), std::mem::size_of_val(vertices));
        gl.bind_vertex_array(Some(self.add_vao));
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.add_vbo));
        // Orphan the buffer when uploading so the driver never stalls waiting on a previous sub-step's draw.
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

    /// One frame of water (Sandbox::display): a new bathymetry when the sand changed, then sub-steps until `total`
    /// seconds are simulated or `max_steps` ran. With CFL amortization only the first sub-step measures its stable
    /// step size; later ones take 0.8 of it, or what is left. The time left over is dropped, as in the C++.
    pub fn run_frame(&mut self, gl: &glow::Context, terrain: &Terrain, sand_changed: bool, mut total: f32, max_steps: u32, adders: &Adders) {
        self.restore_nearest(gl);
        if sand_changed {
            self.update_bathymetry(gl, terrain);
        }
        let positive_input = self.water_deposit > 0.0 || adders.global > 0.0 || adders.rain.as_ref().is_some_and(|r| r.strength > 0.0);
        if positive_input {
            self.has_water = true;
            self.has_snow = true;
        }
        if !self.has_water && !self.clear_pending {
            Self::done(gl);
            return;
        }
        // Query CULL_FACE once per frame (only needed if a rain disc draws).
        let culling = adders.rain.is_some() && unsafe { gl.is_enabled(glow::CULL_FACE) };
        let mut steps = 0;
        let mut safe = 0.0f32;
        while steps < max_steps && total > 1.0e-8 {
            let taken = if self.amortize_cfl && steps > 0 {
                self.max_step_size = if safe < total { safe } else { total };
                self.step(gl, true, adders, culling)
            } else {
                self.max_step_size = total;
                let t = self.step(gl, false, adders, culling);
                safe = t * 0.8;
                t
            };
            total -= taken;
            steps += 1;
        }
        Self::done(gl);
    }

    /// The current water surface (and momentum) grid and bathymetry grid, for the animation layers.
    pub fn grids(&self) -> (glow::Texture, glow::Texture) {
        (self.quantity[self.current_quantity], self.bathymetry[self.current_bathymetry])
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

    /// Current `(bathymetry, quantity, snow)` rectangle textures for remote 3D streaming readback.
    pub fn textures(&self) -> (glow::Texture, glow::Texture, glow::Texture) {
        (self.bathymetry[self.current_bathymetry], self.quantity[self.current_quantity], self.snow[self.current_snow])
    }

    /// Converts a grid-space `(x, y)` coordinate (cm from the domain's lower-left corner) onto the camera-space base plane.
    pub fn grid_to_camera(&self, xy: [f32; 2]) -> Vec3 {
        geom::transform_point(&self.base_inverse, [self.domain_min[0] + xy[0] as f64, self.domain_min[1] + xy[1] as f64, 0.0])
    }

    /// What the surface shader needs to colour wet sand (SurfaceRenderer's water uniforms).
    pub fn look(&mut self, gl: &glow::Context, opacity: f32, animation_time: f32) -> WaterLook {
        self.apply_pending_clear(gl);
        let b = self.bathymetry[self.current_bathymetry];
        let s = self.snow[self.current_snow];
        let q = self.quantity[self.current_quantity];
        self.last_look = Some([b, s, q]);
        WaterLook {
            transform: self.texture_transform,
            bathymetry: b,
            snow: s,
            quantity: q,
            cell_size: self.cell_size,
            opacity,
            animation_time,
            color: [0.0, 0.0, 1.0],
            reflection_color: [1.0, 1.0, 1.0],
        }
    }

    /// The water surface height of every cell, row 0 first (readQuantityTexture with GL_RED).
    pub fn read_levels(&self, gl: &glow::Context) -> Vec<f32> {
        gl::read_texture(gl, self.quantity[self.current_quantity], self.size.0, self.size.1, glow::RED, 1)
    }

    /// Draws a translucent blue disc of the given radius flat on the base plane around `center`, over the picture:
    /// the marker under the pointer while rain or drying is held.
    pub fn draw_marker(&self, gl: &glow::Context, pmv: &Mat4, center: Vec3, radius: f64) {
        let mut vertices: [AddVertex; RAIN_POLYGON_LEN + RAIN_STRIP_LEN] = [[0.0; 4]; RAIN_POLYGON_LEN + RAIN_STRIP_LEN];
        let (poly_len, _) = write_rain_disc(&Rain { center, radius, strength: 0.0 }, self.axis(0), self.axis(1), [0.0; 2], &mut vertices);
        self.programs.marker.bind(gl);
        unsafe {
            gl.uniform_matrix_4_f32_slice(self.programs.marker_locs.pmv.as_ref(), false, &gl::column_major(pmv));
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
        // Fudge: two cell diagonals, 0.5; half of it inside and outside the radius.
        assert_eq!(polygon.len(), 32);
        assert_eq!(strip.len(), 66);
        assert!(polygon.iter().all(|v| v[3] == 0.25 && ((v[0] - 1.0).hypot(v[1] - 2.0) - 4.75).abs() < 1e-5 && v[2] == -100.0));
        assert_eq!(strip[0], [6.25, 2.0, -100.0, 0.0]);
        assert_eq!(strip[1], [5.75, 2.0, -100.0, 0.25]);
        assert_eq!(strip[64..], strip[..2]);
        assert!(strip.chunks(2).all(|p| p[0][3] == 0.0 && p[1][3] == 0.25));
        // A disc smaller than the fudge has no full-strength part.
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
