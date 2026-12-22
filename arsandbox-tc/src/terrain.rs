// AR Sandbox TC: the terrain picture (depth image as a surface, coloured by height, with contour lines).
// Copyright (C) 2026 the AR Sandbox TC authors. Based on DepthImageRenderer.cpp and SurfaceRenderer.cpp of the
// AR Sandbox by Oliver Kreylos.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use crate::boxlayout::BoxLayout;
use crate::colormap::ColorMap;
use crate::depth::{lens, Intrinsics};
use crate::geom::{self, Mat4, Plane};
use crate::layers::LayerLook;
use crate::gl::{self, glow, Framebuffer, Mesh, Program};
use glow::HasContext;
use std::path::{Path, PathBuf};

/// What the water part hands the surface shader so it can colour wet sand.
pub struct WaterLook {
    pub transform: Mat4,
    pub bathymetry: glow::Texture,
    pub snow: glow::Texture,
    pub quantity: glow::Texture,
    pub cell_size: [f32; 2],
    pub opacity: f32,
    pub animation_time: f32,
    pub color: [f32; 3],
    pub reflection_color: [f32; 3],
}

/// Four camera-space inward half-space planes `[nx, ny, nz, d]` (in cm) matching `layout.corners`
/// (ordered LL, LR, UL, UR as in `BoxLayout`), perpendicular to `layout.base_plane.normal`.
/// A point `p` lies inside the box prism when `dot(plane, [p, 1.0]) >= 0.0`.
/// Handles both CCW and CW corner winding; degenerate edges produce a pass-through plane.
pub fn box_edge_planes(layout: &BoxLayout) -> [[f32; 4]; 4] {
    let n_mag = geom::mag(layout.base_plane.normal);
    if n_mag == 0.0 || !n_mag.is_finite() {
        return [[0.0, 0.0, 0.0, 1.0]; 4];
    }
    let n = geom::scale(layout.base_plane.normal, 1.0 / n_mag);
    let c = &layout.corners;
    let mut center = [0.0; 3];
    for p in c {
        center = geom::add(center, *p);
    }
    let center = geom::scale(center, 0.25);
    // Perimeter order for BoxLayout's (LL, LR, UL, UR): (0, 1), (1, 3), (3, 2), (2, 0).
    [(0, 1), (1, 3), (3, 2), (2, 0)].map(|(a, b)| {
        let raw = geom::cross(n, geom::sub(c[b], c[a]));
        let len = geom::mag(raw);
        if len == 0.0 || !len.is_finite() {
            return [0.0, 0.0, 0.0, 1.0];
        }
        let mut inward = geom::scale(raw, 1.0 / len);
        if geom::dot(inward, geom::sub(center, c[a])) < 0.0 {
            inward = geom::scale(inward, -1.0);
        }
        let d = -geom::dot(inward, c[a]);
        if !inward.iter().all(|v| v.is_finite()) || !d.is_finite() {
            return [0.0, 0.0, 0.0, 1.0];
        }
        [inward[0] as f32, inward[1] as f32, inward[2] as f32, d as f32]
    })
}

/// The grid as a triangle list, in exactly the triangles Mesa makes of the C++ program's quad strips (index order
/// (x, y), (x, y-1) per column; draw_decompose_tmp.h emits (i+2, i, i+3) and (i, i+1, i+3)). The vertex order
/// inside each triangle changes llvmpipe's interpolation rounding, so strips with the same diagonal are not
/// enough: they left the water up to 0.044 cm off the C++ dumps, this order matches them bit for bit.
/// Quads are emitted in vertical strips so consecutive rows stay hot in the GPU post-transform vertex cache
/// while preserving the exact vertex order inside every triangle.
pub fn grid_indices(w: usize, h: usize) -> Vec<u32> {
    if w < 2 || h < 2 {
        return Vec::new();
    }
    const TILE_WIDTH: usize = 16;
    let mut ix = Vec::with_capacity((h - 1) * (w - 1) * 6);
    for x0 in (0..w - 1).step_by(TILE_WIDTH) {
        let x1 = (x0 + TILE_WIDTH).min(w - 1);
        for y in 1..h {
            let row = y * w;
            let prev = row - w;
            for x in x0..x1 {
                let (i0, i1, i2, i3) = (row + x, prev + x, row + x + 1, prev + x + 1);
                ix.extend([i2, i0, i3, i0, i1, i3].map(|i| i as u32));
            }
        }
    }
    ix
}

struct ContourPass {
    size: (usize, usize),
    texture: glow::Texture,
    fb: Framebuffer,
    /// `(depth_version, viewport, pmv bits)` of the last rendered corner elevations.
    key: Option<(u64, (usize, usize), [u32; 16])>,
}

struct SurfaceVariant {
    key: (bool, bool, bool, bool), // (contour, water, lava, layers)
    program: Program,
    color_map_version: u64,
    pmv_dp: Option<glow::UniformLocation>,
    height_plane_eq: Option<glow::UniformLocation>,
    contour_factor: Option<glow::UniformLocation>,
    water_transform: Option<glow::UniformLocation>,
    water_cell_size: Option<glow::UniformLocation>,
    water_opacity: Option<glow::UniformLocation>,
    water_animation_time: Option<glow::UniformLocation>,
    water_color: Option<glow::UniformLocation>,
    water_reflection_color: Option<glow::UniformLocation>,
    layer_transform: Option<glow::UniformLocation>,
    layer_size: Option<glow::UniformLocation>,
    layer_count: Option<glow::UniformLocation>,
    layer_params: Option<glow::UniformLocation>,
}

impl SurfaceVariant {
    fn new(gl: &glow::Context, key: (bool, bool, bool, bool), program: Program, depth_projection: &Mat4, clip_planes: &[[f32; 4]; 4]) -> SurfaceVariant {
        program.bind(gl);
        unsafe {
            for (name, unit) in [
                ("depthSampler", 0),
                ("heightColorMapSampler", 1),
                ("pixelCornerElevationSampler", 2),
                ("bathymetrySampler", 3),
                ("snowSampler", 4),
                ("quantitySampler", 5),
                ("layerSampler", 6),
            ] {
                if let Some(loc) = program.uniform_location(name) {
                    gl.uniform_1_i32(Some(loc), unit);
                }
            }
            if let Some(loc) = program.uniform_location("depthProjection") {
                gl.uniform_matrix_4_f32_slice(Some(loc), false, &gl::column_major(depth_projection));
            }
            if let Some(loc) = program.uniform_location("boxClipPlanes") {
                gl.uniform_4_f32_slice(Some(loc), clip_planes.as_flattened());
            }
        }
        let u = |n: &str| program.uniform_location(n).cloned();
        let pmv_dp = u("projectionModelviewDepthProjection");
        let height_plane_eq = u("heightColorMapPlaneEq");
        let contour_factor = u("contourLineFactor");
        let water_transform = u("waterTransform");
        let water_cell_size = u("waterCellSize");
        let water_opacity = u("waterOpacity");
        let water_animation_time = u("waterAnimationTime");
        let water_color = u("waterColor");
        let water_reflection_color = u("waterReflectionColor");
        let layer_transform = u("layerTransform");
        let layer_size = u("layerSize");
        let layer_count = u("layerCount");
        let layer_params = u("layerParams");
        SurfaceVariant {
            key,
            program,
            color_map_version: 0,
            pmv_dp,
            height_plane_eq,
            contour_factor,
            water_transform,
            water_cell_size,
            water_opacity,
            water_animation_time,
            water_color,
            water_reflection_color,
            layer_transform,
            layer_size,
            layer_count,
            layer_params,
        }
    }
}

/// Draws the sand surface. Owns the depth texture, the grid and the surface shaders.
pub struct Terrain {
    size: (usize, usize),
    shaders: PathBuf,
    depth_tex: glow::Texture,
    depth_version: u64,
    mesh: Mesh,
    elevation: Program,
    elevation_pmv_dp: Option<glow::UniformLocation>,
    /// Surface shaders by (contour lines, water, lava, animation layers), built when first needed.
    surface: Vec<SurfaceVariant>,
    /// The colour map's heights, lowest and highest, in cm.
    color_range: (f64, f64),
    colormap_tex: glow::Texture,
    color_map_version: u64,
    /// Shared LINEAR/CLAMP_TO_EDGE sampler so drawing water never mutates `water.rs`'s texture parameters.
    water_sampler: glow::Sampler,
    depth_projection: Mat4,
    clip_planes: [[f32; 4]; 4],
    height_plane_eq: [f32; 4],
    contour: Option<ContourPass>,
}

impl Terrain {
    /// One vertex per camera pixel, moved to where the lens put it when the camera reports a distortion; the
    /// shaders still read each vertex's depth at its own camera pixel.
    pub fn new(gl: &glow::Context, shaders: &Path, size: (usize, usize), intrinsics: &Intrinsics, layout: &BoxLayout) -> Result<Terrain, String> {
        let base_plane = &layout.base_plane;
        let clip_planes = box_edge_planes(layout);
        let (w, h) = size;
        let depth_projection = intrinsics.depth_projection;
        let depth_tex = gl::rect_texture(gl, glow::R32F, w, h, glow::RED, glow::FLOAT, Some(gl::bytes_of(&vec![0.0f32; w * h])))?;
        let mesh = Mesh::new(gl, &lens::grid_positions(intrinsics, w, h), Some(&grid_indices(w, h)))?;
        let vs = gl::shader_source(shaders, "SurfaceElevationShader.vs")?;
        let fs = gl::shader_source(shaders, "SurfaceElevationShader.fs")?;
        let elevation = Program::new(gl, "SurfaceElevationShader", &[gl::GLSL_VERSION, &vs], &[gl::GLSL_VERSION, &fs])?;
        let colormap_tex = unsafe { gl.create_texture()? };
        unsafe {
            gl.bind_texture(glow::TEXTURE_1D, Some(colormap_tex));
            gl.tex_parameter_i32(glow::TEXTURE_1D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_1D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_1D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
            gl.bind_texture(glow::TEXTURE_1D, None);
        }
        let water_sampler = unsafe {
            let s = gl.create_sampler()?;
            gl.sampler_parameter_i32(s, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
            gl.sampler_parameter_i32(s, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
            gl.sampler_parameter_i32(s, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
            gl.sampler_parameter_i32(s, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
            s
        };
        // Each base plane coefficient in depth image space, from the double matrix, rounded once (DepthImageRenderer::setBasePlane).
        let dpm = &depth_projection;
        let (n, o) = (base_plane.normal, base_plane.offset);
        let base_plane_dic = std::array::from_fn(|i| (dpm[0][i] * n[0] + dpm[1][i] * n[1] + dpm[2][i] * n[2] - dpm[3][i] * o) as f32);
        let weight_dic = std::array::from_fn(|i| dpm[3][i] as f32);
        // Set invariant elevation uniforms once at startup.
        elevation.bind(gl);
        elevation.int(gl, "depthSampler", 0);
        elevation.vec4(gl, "basePlaneDic", base_plane_dic);
        elevation.vec4(gl, "weightDic", weight_dic);
        let elevation_pmv_dp = elevation.uniform_location("projectionModelviewDepthProjection").cloned();
        Ok(Terrain {
            size,
            shaders: shaders.to_path_buf(),
            depth_tex,
            depth_version: 1,
            mesh,
            elevation,
            elevation_pmv_dp,
            surface: Vec::new(),
            color_range: (0.0, 1.0),
            colormap_tex,
            color_map_version: 1,
            water_sampler,
            depth_projection,
            clip_planes,
            height_plane_eq: [0.0; 4],
            contour: None,
        })
    }

    /// Monotonic counter bumped on every depth upload so dependent passes can skip redundant redraws.
    pub fn depth_version(&self) -> u64 {
        self.depth_version
    }

    /// Uploads a new filtered depth image.
    pub fn set_depth_image(&mut self, gl: &glow::Context, values: &[f32]) {
        gl::upload_red(gl, self.depth_tex, self.size.0, self.size.1, values);
        self.depth_version = self.depth_version.wrapping_add(1).max(1);
    }

    /// Sets the colour map and the plane heights are measured from (the base plane, or `heightMapPlane`).
    pub fn set_color_map(&mut self, gl: &glow::Context, map: &ColorMap, plane: &Plane) {
        self.height_plane_eq = map.texture_plane(plane);
        self.color_range = (map.min, map.max);
        self.color_map_version = self.color_map_version.wrapping_add(1).max(1);
        let len = map.entries.len();
        let bytes = gl::bytes_of(map.entries.as_flattened());
        unsafe {
            gl.bind_texture(glow::TEXTURE_1D, Some(self.colormap_tex));
            // glow 0.17 has no tex_sub_image_1d; parameters stay set once from Terrain::new.
            gl.tex_image_1d(glow::TEXTURE_1D, 0, glow::RGB8 as i32, len as i32, 0, glow::RGBA, glow::FLOAT, glow::PixelUnpackData::Slice(Some(bytes)));
            gl.bind_texture(glow::TEXTURE_1D, None);
        }
    }

    fn draw_grid(&self, gl: &glow::Context) {
        let (w, h) = self.size;
        if w < 2 || h < 2 {
            return;
        }
        unsafe {
            gl.bind_vertex_array(Some(self.mesh.vao));
            gl.draw_elements(glow::TRIANGLES, ((w - 1) * (h - 1) * 6) as i32, glow::UNSIGNED_INT, 0);
            gl.bind_vertex_array(None);
        }
    }

    /// Draws elevation above the base plane into a float picture one pixel larger than the viewport, so that
    /// each window pixel can read its four corners (SurfaceRenderer::renderPixelCornerElevations).
    fn draw_corner_elevations(&mut self, gl: &glow::Context, viewport: (usize, usize), pmv: &Mat4) -> Result<(), String> {
        let size = (viewport.0 + 1, viewport.1 + 1);
        let pmv_bits = gl::column_major(pmv).map(f32::to_bits);
        let key = (self.depth_version, viewport, pmv_bits);
        if self.contour.as_ref().is_some_and(|c| c.size != size) {
            let c = self.contour.take().unwrap();
            c.fb.delete(gl);
            unsafe { gl.delete_texture(c.texture) };
        }
        if self.contour.is_none() {
            let texture = gl::rect_texture(gl, glow::R32F, size.0, size.1, glow::RED, glow::FLOAT, None)?;
            let fb = Framebuffer::new(gl, &[texture], Some(size))?;
            self.contour = Some(ContourPass { size, texture, fb, key: None });
        }
        if self.contour.as_ref().is_some_and(|c| c.key == Some(key)) {
            return Ok(());
        }
        let fb_id = self.contour.as_ref().unwrap().fb.id;
        let mut shifted = *pmv;
        let xs = viewport.0 as f64 / size.0 as f64;
        let ys = viewport.1 as f64 / size.1 as f64;
        for j in 0..4 {
            shifted[0][j] *= xs;
            shifted[1][j] *= ys;
        }
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fb_id));
            gl.viewport(0, 0, size.0 as i32, size.1 as i32);
            gl.clear_buffer_f32_slice(glow::COLOR, 0, &[0.0, 0.0, 0.0, 1.0]);
            gl.clear(glow::DEPTH_BUFFER_BIT);
        }
        self.draw_elevation(gl, &shifted);
        if let Some(c) = self.contour.as_mut() {
            c.key = Some(key);
        }
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            gl.viewport(0, 0, viewport.0 as i32, viewport.1 as i32);
        }
        Ok(())
    }

    /// Draws the elevation above the base plane into the current frame buffer with the combined projection and
    /// modelview `pmv` (DepthImageRenderer::renderElevation): for the contour lines and the water's bathymetry.
    pub fn draw_elevation(&self, gl: &glow::Context, pmv: &Mat4) {
        self.elevation.bind(gl);
        unsafe {
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_RECTANGLE, Some(self.depth_tex));
            gl.uniform_matrix_4_f32_slice(self.elevation_pmv_dp.as_ref(), false, &gl::column_major(&geom::mul(pmv, &self.depth_projection)));
        }
        self.draw_grid(gl);
    }

    pub fn color_range(&self) -> (f64, f64) {
        self.color_range
    }

    fn surface_program(&mut self, gl: &glow::Context, contour: bool, water: bool, lava: bool, layers: bool) -> Result<usize, String> {
        let key = (contour, water, lava, layers);
        if let Some(i) = self.surface.iter().position(|v| v.key == key) {
            return Ok(i);
        }
        let mut defines = String::new();
        let mut pieces = Vec::new();
        if layers {
            defines.push_str("#define LAYERS 1\n");
            pieces.push(gl::shader_source(&self.shaders, "SurfaceAddLayers.fs")?);
        }
        if contour {
            defines.push_str("#define CONTOUR_LINES 1\n");
            pieces.push(gl::shader_source(&self.shaders, "SurfaceAddContourLines.fs")?);
        }
        if water {
            defines.push_str("#define WATER 1\n");
            if lava {
                defines.push_str("#define LAVA 1\n");
            }
            pieces.push(gl::shader_source(&self.shaders, "SurfaceAddWaterColor.fs")?);
        }
        let vs = gl::shader_source(&self.shaders, "Surface.vs")?;
        let fs = gl::shader_source(&self.shaders, "Surface.fs")?;
        let mut fragment: Vec<&str> = vec![gl::GLSL_VERSION, &defines];
        fragment.extend(pieces.iter().map(String::as_str));
        fragment.push(&fs);
        let p = Program::new(gl, "Surface", &[gl::GLSL_VERSION, &defines, &vs], &fragment)?;
        let variant = SurfaceVariant::new(gl, key, p, &self.depth_projection, &self.clip_planes);
        self.surface.push(variant);
        Ok(self.surface.len() - 1)
    }

    /// Draws the surface into the current frame buffer with the combined projection and modelview `pmv`
    /// (the projector matrix). `contour_factor` is 1 / contour line spacing, or `None` for no lines.
    pub fn draw(&mut self, gl: &glow::Context, viewport: (usize, usize), pmv: &Mat4, contour_factor: Option<f32>, water: Option<&WaterLook>, layers: Option<&LayerLook>) -> Result<(), String> {
        if contour_factor.is_some() {
            self.draw_corner_elevations(gl, viewport, pmv)?;
        } else if let Some(c) = self.contour.take() {
            c.fb.delete(gl);
            unsafe { gl.delete_texture(c.texture) };
        }
        let lava = water.is_some_and(|wl| wl.color[0] - wl.color[1].max(wl.color[2]) > 0.15);
        let i = self.surface_program(gl, contour_factor.is_some(), water.is_some(), lava, layers.is_some())?;
        let v = &mut self.surface[i];
        v.program.bind(gl);
        unsafe {
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_RECTANGLE, Some(self.depth_tex));
            gl.active_texture(glow::TEXTURE1);
            gl.bind_texture(glow::TEXTURE_1D, Some(self.colormap_tex));
            if v.color_map_version != self.color_map_version {
                gl.uniform_4_f32_slice(v.height_plane_eq.as_ref(), &self.height_plane_eq);
                v.color_map_version = self.color_map_version;
            }
            if let (Some(f), Some(c)) = (contour_factor, &self.contour) {
                gl.active_texture(glow::TEXTURE2);
                gl.bind_texture(glow::TEXTURE_RECTANGLE, Some(c.texture));
                gl.uniform_1_f32(v.contour_factor.as_ref(), f);
            }
            if let Some(wl) = water {
                gl.uniform_matrix_4_f32_slice(v.water_transform.as_ref(), false, &gl::column_major(&wl.transform));
                for (unit, t) in [(3u32, wl.bathymetry), (4, wl.snow), (5, wl.quantity)] {
                    gl.active_texture(glow::TEXTURE0 + unit);
                    gl.bind_texture(glow::TEXTURE_RECTANGLE, Some(t));
                    gl.bind_sampler(unit, Some(self.water_sampler));
                }
                gl.uniform_2_f32_slice(v.water_cell_size.as_ref(), &wl.cell_size);
                gl.uniform_1_f32(v.water_opacity.as_ref(), wl.opacity);
                gl.uniform_1_f32(v.water_animation_time.as_ref(), wl.animation_time);
                gl.uniform_3_f32_slice(v.water_color.as_ref(), &wl.color);
                gl.uniform_3_f32_slice(v.water_reflection_color.as_ref(), &wl.reflection_color);
            }
            if let Some(l) = layers {
                gl.uniform_matrix_4_f32_slice(v.layer_transform.as_ref(), false, &gl::column_major(&l.transform));
                gl.active_texture(glow::TEXTURE6);
                gl.bind_texture(glow::TEXTURE_2D_ARRAY, Some(l.texture));
                gl.uniform_2_f32_slice(v.layer_size.as_ref(), &l.size);
                gl.uniform_1_i32(v.layer_count.as_ref(), l.params.len() as i32);
                gl.uniform_4_f32_slice(v.layer_params.as_ref(), l.params.as_flattened());
            }
            gl.uniform_matrix_4_f32_slice(v.pmv_dp.as_ref(), false, &gl::column_major(&geom::mul(pmv, &self.depth_projection)));
        }
        self.draw_grid(gl);
        unsafe {
            if water.is_some() {
                for unit in 3..=5 {
                    gl.bind_sampler(unit, None);
                }
            }
            gl.active_texture(glow::TEXTURE0);
        }
        Ok(())
    }

    /// Releases all OpenGL resources owned by this terrain renderer.
    pub fn delete(&mut self, gl: &glow::Context) {
        if let Some(c) = self.contour.take() {
            c.fb.delete(gl);
            unsafe { gl.delete_texture(c.texture) };
        }
        for v in self.surface.drain(..) {
            v.program.delete(gl);
        }
        self.elevation.delete(gl);
        self.mesh.delete(gl);
        unsafe {
            gl.delete_texture(self.depth_tex);
            gl.delete_texture(self.colormap_tex);
            gl.delete_sampler(self.water_sampler);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_triangles_follow_mesa_quad_strip_split() {
        assert_eq!(grid_indices(3, 2), vec![4, 3, 1, 3, 0, 1, 5, 4, 2, 4, 1, 2]);
    }

    #[test]
    fn tiled_grid_matches_row_major_triangle_set_and_vertex_order() {
        let (w, h) = (40, 25);
        let tiled = grid_indices(w, h);
        let mut expected = Vec::with_capacity((h - 1) * (w - 1) * 6);
        for y in 1..h {
            for x in 0..w - 1 {
                let (i0, i1, i2, i3) = (y * w + x, (y - 1) * w + x, y * w + x + 1, (y - 1) * w + x + 1);
                expected.extend([i2, i0, i3, i0, i1, i3].map(|i| i as u32));
            }
        }
        assert_eq!(tiled.len(), expected.len());
        let mut t_tris: Vec<[u32; 3]> = tiled.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
        let mut e_tris: Vec<[u32; 3]> = expected.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
        t_tris.sort_unstable();
        e_tris.sort_unstable();
        assert_eq!(t_tris, e_tris);
        assert!(grid_indices(1, 5).is_empty());
        assert!(grid_indices(5, 1).is_empty());
    }

    #[test]
    fn box_edge_planes_clip_both_windings_and_keep_corners() {
        let signed = |planes: &[[f32; 4]; 4], p: [f64; 3]| {
            planes.map(|pl| pl[0] as f64 * p[0] + pl[1] as f64 * p[1] + pl[2] as f64 * p[2] + pl[3] as f64)
        };
        let inside = |planes: &[[f32; 4]; 4], p: [f64; 3]| signed(planes, p).iter().all(|&d| d >= -1.0e-4);

        // CCW layout (LL, LR, UL, UR) with non-unit normal to check normalization too.
        let ccw = BoxLayout::parse(
            "(0.0, 0.0, 2.0), -200.0\n(-50.0, -40.0, -100.0)\n(50.0, -40.0, -100.0)\n(-50.0, 40.0, -100.0)\n(50.0, 40.0, -100.0)\n",
        )
        .unwrap();
        // CW layout (UL, UR, LL, LR) covering the same rectangle.
        let cw = BoxLayout::parse(
            "(0.0, 0.0, 1.0), -100.0\n(-50.0, 40.0, -100.0)\n(50.0, 40.0, -100.0)\n(-50.0, -40.0, -100.0)\n(50.0, -40.0, -100.0)\n",
        )
        .unwrap();
        // Half-turned CCW layout (as `setup/boxfit.rs` produces when `turn = true`).
        let mut turned = ccw.clone();
        turned.corners.reverse();

        for layout in [&ccw, &cw, &turned] {
            let planes = box_edge_planes(layout);
            // Center and all four corners stay inside, invariant to elevation along base_plane normal.
            for z in [-115.0, -100.0, -85.0] {
                assert!(inside(&planes, [0.0, 0.0, z]));
                for c in &layout.corners {
                    assert!(inside(&planes, [c[0], c[1], z]));
                    let min_d = signed(&planes, [c[0], c[1], z]).into_iter().fold(f64::INFINITY, f64::min);
                    assert!(min_d.abs() < 1.0e-4, "corner signed distance {min_d}");
                }
                // Within the -1e-4 cm outward tolerance: kept (prevents float rounding shaving corners).
                assert!(inside(&planes, [50.00005, 40.0, z]));
                // Strictly outside each of the four sides: rejected.
                assert!(!inside(&planes, [-50.0002, 0.0, z]));
                assert!(!inside(&planes, [50.0002, 0.0, z]));
                assert!(!inside(&planes, [0.0, -40.0002, z]));
                assert!(!inside(&planes, [0.0, 40.0002, z]));
                assert!(!inside(&planes, [55.0, 45.0, z]));
            }
        }

        // Degenerate zero normal / collapsed edges fall back to pass-through planes without NaN.
        let degenerate = BoxLayout {
            base_plane: Plane { normal: [0.0, 0.0, 0.0], offset: 0.0 },
            corners: [[0.0; 3]; 4],
        };
        assert_eq!(box_edge_planes(&degenerate), [[0.0, 0.0, 0.0, 1.0]; 4]);
    }
}
