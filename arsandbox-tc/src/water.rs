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

/// The water settings: today's names, the C++ defaults, and the G0 configuration file where it sets a value
/// (`waterAmortizeCfl true`, `waterEdgeWalls true`). Lengths are in cm: the C++ program multiplies `rainStrength`,
/// `snowLine`, `snowMelt` and `evaporationRate` by scaleFactor/100, which TC does not have yet (scale 100).
#[derive(Clone, Debug)]
pub struct WaterSettings {
    pub water_table_size: (usize, usize),
    /// Simulated seconds per real second; 0 or less runs no water at all.
    pub water_speed: f64,
    pub water_max_steps: u32,
    pub water_min_time_step: f32,
    pub water_amortize_cfl: bool,
    pub water_edge_walls: bool,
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
    /// TC only: radius of the rain disc under the pointer, in cm. Vrui used 3 x its point pick distance; on the
    /// exhibit's desktop set-up (uiFontTextHeight 0.6 inch, display radius 13.75 inch, a 101.6 x 76.2 cm box) that
    /// is 3 x 0.6 x 63.5 / 13.75 = 8.3 cm.
    pub rain_radius: f64,
}

impl Default for WaterSettings {
    fn default() -> WaterSettings {
        WaterSettings {
            water_table_size: (640, 480),
            water_speed: 1.0,
            water_max_steps: 30,
            water_min_time_step: 0.0,
            water_amortize_cfl: true,
            water_edge_walls: true,
            rain_elevation_range: (-1000.0, 1000.0),
            rain_strength: 0.25,
            global_water_add_rate: 0.25,
            global_water_drain_rate: 2.0,
            snow_line: 1000.0,
            snow_melt: 0.0625,
            evaporation_rate: 0.0,
            rain_radius: 8.3,
        }
    }
}

/// A water control command (script or control port), as Sandbox.cpp's control pipe reads it.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// `addWater <rate>` and `addWaterGentle <rate>` (half): change the full-area source's rate, in cm/s.
    AddWater(f32),
    Clear,
    Speed(f64),
    MaxSteps(u32),
    Attenuation(f64),
    RainStrength(f32),
    EvaporationRate(f32),
    SnowLine(f64),
    SnowMelt(f64),
}

/// Parses a water command; `None` if the line is not one.
pub fn parse_command(line: &str) -> Option<Result<Command, String>> {
    let words: Vec<&str> = line.split_whitespace().collect();
    let (name, args) = words.split_first()?;
    let num = |n: usize| -> Result<f64, String> {
        // addWater takes extra words, as in the C++ program; the others need exactly one number.
        let ok = if n == 0 { !args.is_empty() } else { args.len() == n };
        let v = args.first().filter(|_| ok).and_then(|a| a.parse::<f64>().ok()).filter(|v| v.is_finite());
        v.ok_or_else(|| format!("error {name} needs one number"))
    };
    Some(match *name {
        "addWater" => num(0).map(|v| Command::AddWater(v as f32)),
        "addWaterGentle" => num(0).map(|v| Command::AddWater(v as f32 * 0.5)),
        "waterClear" => Ok(Command::Clear),
        "waterSpeed" => num(1).map(Command::Speed),
        "waterMaxSteps" => match args {
            [n] => n.parse().map(Command::MaxSteps).map_err(|_| "error waterMaxSteps needs a whole number from 0".into()),
            _ => Err("error waterMaxSteps needs a whole number from 0".into()),
        },
        "waterAttenuation" => num(1).map(Command::Attenuation),
        "rainStrength" => num(1).map(|v| Command::RainStrength(v as f32)),
        "evaporationRate" => num(1).map(|v| Command::EvaporationRate(v as f32)),
        "snowLine" => num(1).map(Command::SnowLine),
        "snowMelt" => num(1).map(Command::SnowMelt),
        _ => return None,
    })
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

/// The rain disc (Sandbox::renderRainDisk): a 32-sided polygon at full strength, then a strip whose strength falls to
/// 0 over two cell diagonals. `x` and `y` are the water grid's axes in camera space.
pub fn rain_disc(rain: &Rain, x: Vec3, y: Vec3, cell_size: [f32; 2]) -> (Vec<AddVertex>, Vec<AddVertex>) {
    const SEGMENTS: usize = 32;
    let fudge = (cell_size[0] * cell_size[0] + cell_size[1] * cell_size[1]).sqrt() as f64 * 2.0;
    let inner = (rain.radius - fudge * 0.5).max(0.0);
    let outer = rain.radius + fudge * 0.5;
    let at = |p: Vec3, a: f32| [p[0] as f32, p[1] as f32, p[2] as f32, a];
    let point = |c: f64, s: f64, r: f64| geom::add(geom::add(rain.center, geom::scale(x, c * r)), geom::scale(y, s * r));
    let angle = |i: usize| 2.0 * std::f64::consts::PI * i as f64 / SEGMENTS as f64;
    let polygon = (0..SEGMENTS).map(|i| at(point(angle(i).cos(), angle(i).sin(), inner), rain.strength)).collect();
    let mut strip = vec![at(geom::add(rain.center, geom::scale(x, outer)), 0.0), at(geom::add(rain.center, geom::scale(x, inner)), rain.strength)];
    for i in 1..SEGMENTS {
        let (c, s) = (angle(i).cos(), angle(i).sin());
        strip.push(at(point(c, s, outer), 0.0));
        strip.push(at(point(c, s, inner), rain.strength));
    }
    strip.extend_from_slice(&strip[..2].to_vec());
    (polygon, strip)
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
fn base_transform(layout: &BoxLayout) -> (Mat4, Mat4, [Vec3; 4]) {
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
fn ortho(l: f64, r: f64, b: f64, t: f64, n: f64, f: f64) -> Mat4 {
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

struct Programs {
    bathymetry: Program,
    adapt: Program,
    derivative: Program,
    max_step: Program,
    boundary: Program,
    euler: Program,
    runge_kutta: Program,
    add: Program,
    update: Program,
    marker: Program,
}

/// The water table (WaterTable2, traditional mode): the grids live in float textures and every pass is a shader.
pub struct Water {
    size: (usize, usize),
    base: Mat4,
    base_inverse: Mat4,
    domain_min: Vec3,
    domain_max: Vec3,
    cell_size: [f32; 2],
    bathymetry_pmv: Mat4,
    add_pmv: Mat4,
    texture_transform: Mat4,
    theta: f32,
    g: f32,
    epsilon: f32,
    max_propagation_speed: [f32; 2],
    pub attenuation: f32,
    max_step_size: f32,
    amortize_cfl: bool,
    pub snow_line: f32,
    pub snow_melt: f32,
    /// Added to every cell per second (`evaporationRate`, the 1 and 2 keys).
    pub water_deposit: f32,
    /// Dries the outermost cells after each step. Off with edge walls, and then the edge cells' clamped copies act as
    /// open, not closed, boundaries: water crosses the box edge at the edge cell's momentum. That is the C++
    /// behaviour, kept: on maui it adds 3.0% of the water in 1,000 sub-steps; zeroing the edge momentum instead
    /// keeps it within 0.003% (tests/water.rs).
    dry_boundary: bool,
    clear_pending: bool,
    // The double-buffered grids and their current slots; quantity has a third, scratch slot for the Euler step.
    bathymetry: [glow::Texture; 2],
    current_bathymetry: usize,
    snow: [glow::Texture; 2],
    current_snow: usize,
    quantity: [glow::Texture; 3],
    current_quantity: usize,
    derivative: glow::Texture,
    max_step: [glow::Texture; 2],
    water: glow::Texture,
    bathymetry_fb: Framebuffer,
    derivative_fb: Framebuffer,
    max_step_fb: Framebuffer,
    integration_fb: Framebuffer,
    water_fb: Framebuffer,
    programs: Programs,
    quad: Mesh,
    border: Mesh,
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

        let (w, h) = size;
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
        let max_step = [tex(glow::R32F, w, h, glow::RED, &[10000.0])?, tex(glow::R32F, w, h, glow::RED, &[10000.0])?];
        let water = tex(glow::R32F, w, h, glow::RED, &[0.0])?;

        let bathymetry_fb = Framebuffer::new(gl, &bathymetry, None)?;
        let derivative_fb = Framebuffer::new(gl, &[derivative, max_step[0]], None)?;
        let max_step_fb = Framebuffer::new(gl, &max_step, None)?;
        let integration_fb = Framebuffer::new(gl, &[quantity[0], quantity[1], quantity[2], snow[0], snow[1]], None)?;
        let water_fb = Framebuffer::new(gl, &[water], None)?;

        // The C++ program's vertex shader for whole-grid passes, with its numbers printed the same way (%f).
        let pass_vs = format!(
            "in vec2 position;\nvoid main(){{gl_Position=vec4(position.x*{:.6}-1.0,position.y*{:.6}-1.0,0.0,1.0);}}\n",
            2.0 / w as f64,
            2.0 / h as f64
        );
        let pass = |name: &str| -> Result<Program, String> {
            let fs = gl::shader_source(shaders, &format!("{name}.fs"))?;
            Program::new(gl, name, &[gl::GLSL_VERSION, &pass_vs], &[gl::GLSL_VERSION, &fs])
        };
        let add_vs = gl::shader_source(shaders, "Water2WaterAddShader.vs")?;
        let add_fs = gl::shader_source(shaders, "Water2WaterAddShader.fs")?;
        let programs = Programs {
            bathymetry: pass("Water2BathymetryUpdateShader")?,
            adapt: pass("Water2WaterAdaptShader")?,
            derivative: pass("Water2SlopeAndFluxAndDerivativeShader")?,
            max_step: pass("Water2MaxStepSizeShader")?,
            boundary: pass("Water2BoundaryShader")?,
            euler: pass("Water2EulerStepShader")?,
            runge_kutta: pass("Water2RungeKuttaStepShader")?,
            add: Program::new(gl, "Water2WaterAddShader", &[gl::GLSL_VERSION, &add_vs], &[gl::GLSL_VERSION, &add_fs])?,
            update: pass("Water2WaterUpdateShader")?,
            marker: Program::new(gl, "PointerMarker", &[gl::GLSL_VERSION, MARKER_VS], &[gl::GLSL_VERSION, MARKER_FS])?,
        };
        let (wf, hf) = (w as f32, h as f32);
        // The C++ program's GL_QUADS, counter-clockwise, and its GL_LINE_LOOP through the outermost cell centres.
        let quad = Mesh::new(gl, &[0.0, 0.0, wf, 0.0, wf, hf, 0.0, hf], None)?;
        let border = Mesh::new(gl, &[0.5, 0.5, wf - 0.5, 0.5, wf - 0.5, hf - 0.5, 0.5, hf - 0.5], None)?;
        let (add_vao, add_vbo) = unsafe {
            let vao = gl.create_vertex_array()?;
            let vbo = gl.create_buffer()?;
            gl.bind_vertex_array(Some(vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, 16, 0);
            gl.enable_vertex_attrib_array(1);
            gl.vertex_attrib_pointer_f32(1, 1, glow::FLOAT, false, 16, 12);
            gl.bind_vertex_array(None);
            (vao, vbo)
        };
        let max_size = cell_size[0].max(cell_size[1]).max(1.0);
        Ok(Water {
            size,
            base,
            base_inverse,
            domain_min,
            domain_max,
            cell_size,
            bathymetry_pmv,
            add_pmv,
            texture_transform,
            theta: 1.3,
            g: 9.81,
            epsilon: 0.01 * max_size,
            max_propagation_speed,
            attenuation: 127.0 / 128.0,
            max_step_size: 1.0,
            amortize_cfl: settings.water_amortize_cfl,
            snow_line: clamp(settings.snow_line, elevation.0, elevation.1) as f32,
            snow_melt: settings.snow_melt as f32,
            water_deposit: settings.evaporation_rate as f32,
            dry_boundary: !settings.water_edge_walls,
            clear_pending: false,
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
            border,
            add_vao,
            add_vbo,
        })
    }

    pub fn size(&self) -> (usize, usize) {
        self.size
    }

    /// Camera space to upright elevation space (WaterTable2::getBaseTransform).
    pub fn base_transform(&self) -> &Mat4 {
        &self.base
    }

    /// Empties the water before the next step or picture (requestClearWater).
    pub fn request_clear(&mut self) {
        self.clear_pending = true;
    }

    fn draw_quad(&self, gl: &glow::Context) {
        unsafe {
            gl.bind_vertex_array(Some(self.quad.vao));
            gl.draw_arrays(glow::TRIANGLE_FAN, 0, 4);
            gl.bind_vertex_array(None);
        }
    }

    /// Binds a grid texture for nearest sampling, as every simulation pass reads it.
    fn bind(gl: &glow::Context, p: &Program, name: &str, unit: u32, tex: glow::Texture) {
        p.texture(gl, name, unit, glow::TEXTURE_RECTANGLE, tex);
        gl::set_linear(gl, tex, false);
    }

    /// Selects a frame buffer, its draw buffers (attachment numbers) and the viewport.
    fn target(gl: &glow::Context, fb: &Framebuffer, attachments: &[u32], size: (usize, usize)) {
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fb.id));
            let bufs: Vec<u32> = attachments.iter().map(|a| glow::COLOR_ATTACHMENT0 + a).collect();
            gl.draw_buffers(&bufs);
            gl.viewport(0, 0, size.0 as i32, size.1 as i32);
        }
    }

    fn apply_pending_clear(&mut self, gl: &glow::Context) {
        if !self.clear_pending {
            return;
        }
        for i in 0..3 {
            Self::target(gl, &self.integration_fb, &[i], self.size);
            unsafe { gl.clear_buffer_f32_slice(glow::COLOR, 0, &[self.domain_min[2] as f32, 0.0, 0.0, 0.0]) };
        }
        self.current_quantity = 0;
        self.clear_pending = false;
        unsafe { gl.bind_framebuffer(glow::FRAMEBUFFER, None) };
    }

    /// Renders the sand into a new bathymetry grid and moves the water surface with the ground (updateBathymetry).
    pub fn update_bathymetry(&mut self, gl: &glow::Context, terrain: &Terrain) {
        let (old_b, new_b) = (self.current_bathymetry, 1 - self.current_bathymetry);
        let (old_q, new_q) = (self.current_quantity, 1 - self.current_quantity);
        Self::target(gl, &self.bathymetry_fb, &[new_b as u32], (self.size.0 - 1, self.size.1 - 1));
        unsafe { gl.clear_buffer_f32_slice(glow::COLOR, 0, &[self.domain_min[2] as f32, 0.0, 0.0, 1.0]) };
        terrain.draw_elevation(gl, &self.bathymetry_pmv);
        Self::target(gl, &self.integration_fb, &[new_q as u32], self.size);
        let p = &self.programs.bathymetry;
        p.bind(gl);
        Self::bind(gl, p, "oldBathymetrySampler", 0, self.bathymetry[old_b]);
        Self::bind(gl, p, "newBathymetrySampler", 1, self.bathymetry[new_b]);
        Self::bind(gl, p, "quantitySampler", 2, self.quantity[old_q]);
        self.draw_quad(gl);
        self.current_bathymetry = new_b;
        self.current_quantity = new_q;
        Self::done(gl);
    }

    /// Sets the water surface to the given cell-centred levels, lifted to the ground where they are below it, with no
    /// flow (setWaterLevel and its water adapt pass).
    pub fn set_water_level(&mut self, gl: &glow::Context, levels: &[f32]) {
        let (old_q, new_q) = (self.current_quantity, 1 - self.current_quantity);
        let (w, h) = self.size;
        // A red-only upload sets the flow components to 0, as glTexSubImage2D(GL_RED) does in the C++ program.
        gl::upload_red(gl, self.quantity[old_q], w, h, levels);
        Self::target(gl, &self.integration_fb, &[new_q as u32], self.size);
        let p = &self.programs.adapt;
        p.bind(gl);
        Self::bind(gl, p, "bathymetrySampler", 0, self.bathymetry[self.current_bathymetry]);
        Self::bind(gl, p, "newQuantitySampler", 1, self.quantity[old_q]);
        self.draw_quad(gl);
        self.current_quantity = new_q;
        Self::done(gl);
    }

    /// The temporal derivative of the quantities in slot `q`, and the largest stable step size if asked
    /// (calcDerivative: the derivative pass, then a min-reduction of the step size grid read back as one pixel).
    fn calc_derivative(&self, gl: &glow::Context, q: usize, measure: bool) -> f32 {
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.derivative_fb.id));
            gl.viewport(0, 0, self.size.0 as i32, self.size.1 as i32);
        }
        let p = &self.programs.derivative;
        p.bind(gl);
        p.vec2(gl, "cellSize", self.cell_size);
        p.float(gl, "theta", self.theta);
        p.float(gl, "g", self.g);
        p.float(gl, "epsilon", self.epsilon);
        p.vec2(gl, "maxPropagationSpeed", self.max_propagation_speed);
        Self::bind(gl, p, "bathymetrySampler", 0, self.bathymetry[self.current_bathymetry]);
        Self::bind(gl, p, "quantitySampler", 1, self.quantity[q]);
        self.draw_quad(gl);
        if !measure {
            return self.max_step_size;
        }
        let p = &self.programs.max_step;
        p.bind(gl);
        let mut reduced = self.size;
        let mut current = 0;
        while reduced.0 > 1 || reduced.1 > 1 {
            let next = (reduced.0.div_ceil(2), reduced.1.div_ceil(2));
            // The whole-grid quad, drawn into the smaller viewport, covers it exactly.
            Self::target(gl, &self.max_step_fb, &[1 - current as u32], next);
            p.vec2(gl, "fullTextureSize", [(reduced.0 - 1) as f32, (reduced.1 - 1) as f32]);
            Self::bind(gl, p, "maxStepSizeSampler", 0, self.max_step[current]);
            self.draw_quad(gl);
            reduced = next;
            current = 1 - current;
        }
        let mut px = [0u8; 4];
        unsafe {
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(self.max_step_fb.id));
            gl.read_buffer(glow::COLOR_ATTACHMENT0 + current as u32);
            gl.read_pixels(0, 0, 1, 1, glow::RED, glow::FLOAT, glow::PixelPackData::Slice(Some(&mut px)));
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, None);
        }
        let measured = f32::from_ne_bytes(px);
        // Math::min(stepSize, maxStepSize): a < b ? a : b.
        if measured < self.max_step_size {
            measured
        } else {
            self.max_step_size
        }
    }

    /// One simulation step (runSimulationStep): derivative, Euler step, derivative of that, Runge-Kutta step, dry
    /// boundary, then the water adders and the water update. With `force`, the step is the set maximum step size
    /// instead of a measured one. Returns the step size taken.
    fn step(&mut self, gl: &glow::Context, force: bool, adders: &Adders) -> f32 {
        self.apply_pending_clear(gl);
        let cur = self.current_quantity;
        let step = self.calc_derivative(gl, cur, !force);
        let attenuation = self.attenuation.powf(step);

        Self::target(gl, &self.integration_fb, &[2], self.size);
        let p = &self.programs.euler;
        p.bind(gl);
        p.float(gl, "stepSize", step);
        p.float(gl, "attenuation", attenuation);
        Self::bind(gl, p, "quantitySampler", 0, self.quantity[cur]);
        Self::bind(gl, p, "derivativeSampler", 1, self.derivative);
        self.draw_quad(gl);

        self.calc_derivative(gl, 2, false);

        Self::target(gl, &self.integration_fb, &[1 - cur as u32], self.size);
        let p = &self.programs.runge_kutta;
        p.bind(gl);
        p.float(gl, "stepSize", step);
        p.float(gl, "attenuation", attenuation);
        Self::bind(gl, p, "quantitySampler", 0, self.quantity[cur]);
        Self::bind(gl, p, "quantityStarSampler", 1, self.quantity[2]);
        Self::bind(gl, p, "derivativeSampler", 2, self.derivative);
        self.draw_quad(gl);

        if self.dry_boundary {
            let p = &self.programs.boundary;
            p.bind(gl);
            Self::bind(gl, p, "bathymetrySampler", 0, self.bathymetry[self.current_bathymetry]);
            unsafe {
                gl.bind_vertex_array(Some(self.border.vao));
                gl.draw_arrays(glow::LINE_LOOP, 0, 4);
                gl.bind_vertex_array(None);
            }
        }
        self.current_quantity = 1 - cur;

        // The C++ program always has render functions registered (hand rain and the full-area source), so these
        // two passes run in every step, even when nothing is added.
        Self::target(gl, &self.water_fb, &[0], self.size);
        unsafe {
            gl.clear_buffer_f32_slice(glow::COLOR, 0, &[self.water_deposit * step, 0.0, 0.0, 0.0]);
        }
        self.draw_adders(gl, step, adders);

        let (q, s) = (self.current_quantity, self.current_snow);
        Self::target(gl, &self.integration_fb, &[1 - q as u32, 3 + 1 - s as u32], self.size);
        let p = &self.programs.update;
        p.bind(gl);
        Self::bind(gl, p, "bathymetrySampler", 0, self.bathymetry[self.current_bathymetry]);
        Self::bind(gl, p, "snowSampler", 1, self.snow[s]);
        Self::bind(gl, p, "quantitySampler", 2, self.quantity[q]);
        Self::bind(gl, p, "waterSampler", 3, self.water);
        p.float(gl, "snowLine", self.snow_line);
        p.float(gl, "snowMelt", self.snow_melt * step);
        self.draw_quad(gl);
        self.current_snow = 1 - s;
        self.current_quantity = 1 - q;
        step
    }

    /// Adds the water sources and sinks into the water grid with additive blending (step 5 of runSimulationStep).
    fn draw_adders(&self, gl: &glow::Context, step: f32, adders: &Adders) {
        let mut vertices: Vec<AddVertex> = Vec::new();
        let mut draws = Vec::new();
        if adders.global != 0.0 {
            // Sandbox::addGlobalWater: one quad over the whole domain, on the base plane.
            let (a, b) = (self.domain_min, self.domain_max);
            for (x, y) in [(a[0], a[1]), (b[0], a[1]), (b[0], b[1]), (a[0], b[1])] {
                let p = geom::transform_point(&self.base_inverse, [x, y, 0.0]);
                vertices.push([p[0] as f32, p[1] as f32, p[2] as f32, adders.global]);
            }
            draws.push((glow::TRIANGLE_FAN, 0, 4));
        }
        if let Some(rain) = &adders.rain {
            let (polygon, strip) = rain_disc(rain, self.axis(0), self.axis(1), self.cell_size);
            draws.push((glow::TRIANGLE_FAN, vertices.len(), polygon.len()));
            vertices.extend(polygon);
            draws.push((glow::TRIANGLE_STRIP, vertices.len(), strip.len()));
            vertices.extend(strip);
        }
        if draws.is_empty() {
            return;
        }
        let p = &self.programs.add;
        p.bind(gl);
        p.mat4(gl, "pmv", &self.add_pmv);
        p.float(gl, "stepSize", step);
        unsafe {
            let culling = gl.is_enabled(glow::CULL_FACE);
            gl.disable(glow::CULL_FACE);
            gl.enable(glow::BLEND);
            gl.blend_func(glow::ONE, glow::ONE);
            self.draw_vertices(gl, &vertices, &draws);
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

    unsafe fn draw_vertices(&self, gl: &glow::Context, vertices: &[AddVertex], draws: &[(u32, usize, usize)]) {
        let flat: Vec<f32> = vertices.iter().flatten().copied().collect();
        gl.bind_vertex_array(Some(self.add_vao));
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.add_vbo));
        gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, gl::bytes_of(&flat), glow::STREAM_DRAW);
        for (mode, first, count) in draws {
            gl.draw_arrays(*mode, *first as i32, *count as i32);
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
        if sand_changed {
            self.update_bathymetry(gl, terrain);
        }
        let mut steps = 0;
        let mut safe = 0.0f32;
        while steps < max_steps && total > 1.0e-8 {
            let taken = if self.amortize_cfl && steps > 0 {
                self.max_step_size = if safe < total { safe } else { total };
                self.step(gl, true, adders)
            } else {
                self.max_step_size = total;
                let t = self.step(gl, false, adders);
                safe = t * 0.8;
                t
            };
            total -= taken;
            steps += 1;
        }
        Self::done(gl);
    }

    /// What the surface shader needs to colour wet sand (SurfaceRenderer's water uniforms).
    pub fn look(&mut self, gl: &glow::Context, opacity: f32, animation_time: f32) -> WaterLook {
        self.apply_pending_clear(gl);
        WaterLook {
            transform: self.texture_transform,
            bathymetry: self.bathymetry[self.current_bathymetry],
            snow: self.snow[self.current_snow],
            quantity: self.quantity[self.current_quantity],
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
        let (polygon, _) = rain_disc(&Rain { center, radius, strength: 0.0 }, self.axis(0), self.axis(1), [0.0; 2]);
        let p = &self.programs.marker;
        p.bind(gl);
        p.mat4(gl, "pmv", pmv);
        unsafe {
            let (depth, culling) = (gl.is_enabled(glow::DEPTH_TEST), gl.is_enabled(glow::CULL_FACE));
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::CULL_FACE);
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
            self.draw_vertices(gl, &polygon, &[(glow::TRIANGLE_FAN, 0, polygon.len())]);
            gl.disable(glow::BLEND);
            if depth {
                gl.enable(glow::DEPTH_TEST);
            }
            if culling {
                gl.enable(glow::CULL_FACE);
            }
        }
    }

    pub fn delete(&self, gl: &glow::Context) {
        let p = &self.programs;
        for prog in [&p.bathymetry, &p.adapt, &p.derivative, &p.max_step, &p.boundary, &p.euler, &p.runge_kutta, &p.add, &p.update, &p.marker] {
            prog.delete(gl);
        }
        for fb in [&self.bathymetry_fb, &self.derivative_fb, &self.max_step_fb, &self.integration_fb, &self.water_fb] {
            fb.delete(gl);
        }
        self.quad.delete(gl);
        self.border.delete(gl);
        unsafe {
            gl.delete_vertex_array(self.add_vao);
            gl.delete_buffer(self.add_vbo);
            let textures = self.bathymetry.iter().chain(&self.snow).chain(&self.quantity).chain(&self.max_step).chain([&self.derivative, &self.water]);
            for t in textures {
                gl.delete_texture(*t);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_parse() {
        assert_eq!(parse_command("addWater 0.8"), Some(Ok(Command::AddWater(0.8))));
        assert_eq!(parse_command("addWater -0.8 extra"), Some(Ok(Command::AddWater(-0.8))));
        assert_eq!(parse_command("addWaterGentle 1"), Some(Ok(Command::AddWater(0.5))));
        assert_eq!(parse_command("waterClear"), Some(Ok(Command::Clear)));
        assert_eq!(parse_command("waterMaxSteps 12"), Some(Ok(Command::MaxSteps(12))));
        assert_eq!(parse_command("waterAttenuation 0.01"), Some(Ok(Command::Attenuation(0.01))));
        assert_eq!(parse_command("evaporationRate -0.5"), Some(Ok(Command::EvaporationRate(-0.5))));
        assert!(parse_command("addWater").unwrap().is_err());
        assert!(parse_command("waterSpeed 1 2").unwrap().is_err());
        assert!(parse_command("waterMaxSteps -1").unwrap().is_err());
        assert!(parse_command("snowLine nan").unwrap().is_err());
        assert_eq!(parse_command("useContourLines on"), None);
    }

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
