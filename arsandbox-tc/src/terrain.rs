// AR Sandbox TC: the terrain picture (depth image as a surface, coloured by height, with contour lines).
// Copyright (C) 2026 the AR Sandbox TC authors. Based on DepthImageRenderer.cpp and SurfaceRenderer.cpp of the
// AR Sandbox by Oliver Kreylos.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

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

/// The grid as a triangle list, in exactly the triangles Mesa makes of the C++ program's quad strips (index order
/// (x, y), (x, y-1) per column; draw_decompose_tmp.h emits (i+2, i, i+3) and (i, i+1, i+3)). The vertex order
/// inside each triangle changes llvmpipe's interpolation rounding, so strips with the same diagonal are not
/// enough: they left the water up to 0.044 cm off the C++ dumps, this order matches them bit for bit.
pub fn grid_indices(w: usize, h: usize) -> Vec<u32> {
    let mut ix = Vec::with_capacity((h - 1) * (w - 1) * 6);
    for y in 1..h {
        for x in 0..w - 1 {
            let (i0, i1, i2, i3) = (y * w + x, (y - 1) * w + x, y * w + x + 1, (y - 1) * w + x + 1);
            ix.extend([i2, i0, i3, i0, i1, i3].map(|i| i as u32));
        }
    }
    ix
}

struct ContourPass {
    size: (usize, usize),
    texture: glow::Texture,
    fb: Framebuffer,
}

/// Draws the sand surface. Owns the depth texture, the grid and the surface shaders.
pub struct Terrain {
    size: (usize, usize),
    shaders: PathBuf,
    depth_tex: glow::Texture,
    mesh: Mesh,
    elevation: Program,
    /// Surface shaders by (contour lines, water, animation layers), built when first needed.
    surface: Vec<((bool, bool, bool), Program)>,
    /// The colour map's heights, lowest and highest, in cm.
    color_range: (f64, f64),
    colormap_tex: glow::Texture,
    depth_projection: Mat4,
    base_plane_dic: [f32; 4],
    weight_dic: [f32; 4],
    height_plane_eq: [f32; 4],
    contour: Option<ContourPass>,
}

impl Terrain {
    /// One vertex per camera pixel, moved to where the lens put it when the camera reports a distortion; the
    /// shaders still read each vertex's depth at its own camera pixel.
    pub fn new(gl: &glow::Context, shaders: &Path, size: (usize, usize), intrinsics: &Intrinsics, base_plane: &Plane) -> Result<Terrain, String> {
        let (w, h) = size;
        let depth_projection = intrinsics.depth_projection;
        let depth_tex = gl::rect_texture(gl, glow::R32F, w, h, glow::RED, glow::FLOAT, Some(gl::bytes_of(&vec![0.0f32; w * h])))?;
        let mesh = Mesh::new(gl, &lens::grid_positions(intrinsics, w, h), Some(&grid_indices(w, h)))?;
        let vs = gl::shader_source(shaders, "SurfaceElevationShader.vs")?;
        let fs = gl::shader_source(shaders, "SurfaceElevationShader.fs")?;
        let elevation = Program::new(gl, "SurfaceElevationShader", &[gl::GLSL_VERSION, &vs], &[gl::GLSL_VERSION, &fs])?;
        let colormap_tex = unsafe { gl.create_texture()? };
        // Each base plane coefficient in depth image space, from the double matrix, rounded once (DepthImageRenderer::setBasePlane).
        let dpm = &depth_projection;
        let (n, o) = (base_plane.normal, base_plane.offset);
        let base_plane_dic = std::array::from_fn(|i| (dpm[0][i] * n[0] + dpm[1][i] * n[1] + dpm[2][i] * n[2] - dpm[3][i] * o) as f32);
        let weight_dic = std::array::from_fn(|i| dpm[3][i] as f32);
        Ok(Terrain {
            size,
            shaders: shaders.to_path_buf(),
            depth_tex,
            mesh,
            elevation,
            surface: Vec::new(),
            color_range: (0.0, 1.0),
            colormap_tex,
            depth_projection,
            base_plane_dic,
            weight_dic,
            height_plane_eq: [0.0; 4],
            contour: None,
        })
    }

    pub fn depth_projection(&self) -> &Mat4 {
        &self.depth_projection
    }

    pub fn depth_texture(&self) -> glow::Texture {
        self.depth_tex
    }

    pub fn size(&self) -> (usize, usize) {
        self.size
    }

    /// Uploads a new filtered depth image.
    pub fn set_depth_image(&self, gl: &glow::Context, values: &[f32]) {
        gl::upload_red(gl, self.depth_tex, self.size.0, self.size.1, values);
    }

    /// Sets the colour map and the plane heights are measured from (the base plane, or `heightMapPlane`).
    pub fn set_color_map(&mut self, gl: &glow::Context, map: &ColorMap, plane: &Plane) {
        self.height_plane_eq = map.texture_plane(plane);
        self.color_range = (map.min, map.max);
        let flat: Vec<f32> = map.entries.iter().flatten().copied().collect();
        unsafe {
            gl.bind_texture(glow::TEXTURE_1D, Some(self.colormap_tex));
            gl.tex_parameter_i32(glow::TEXTURE_1D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_1D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_1D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
            gl.tex_image_1d(glow::TEXTURE_1D, 0, glow::RGB8 as i32, map.entries.len() as i32, 0, glow::RGBA, glow::FLOAT, glow::PixelUnpackData::Slice(Some(gl::bytes_of(&flat))));
            gl.bind_texture(glow::TEXTURE_1D, None);
        }
    }

    fn draw_grid(&self, gl: &glow::Context) {
        let (w, h) = self.size;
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
        if self.contour.as_ref().is_some_and(|c| c.size != size) {
            let c = self.contour.take().unwrap();
            c.fb.delete(gl);
            unsafe { gl.delete_texture(c.texture) };
        }
        if self.contour.is_none() {
            let texture = gl::rect_texture(gl, glow::R32F, size.0, size.1, glow::RED, glow::FLOAT, None)?;
            let fb = Framebuffer::new(gl, &[texture], Some(size))?;
            self.contour = Some(ContourPass { size, texture, fb });
        }
        let c = self.contour.as_ref().unwrap();
        let mut shifted = *pmv;
        let xs = viewport.0 as f64 / size.0 as f64;
        let ys = viewport.1 as f64 / size.1 as f64;
        for j in 0..4 {
            shifted[0][j] *= xs;
            shifted[1][j] *= ys;
        }
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(c.fb.id));
            gl.viewport(0, 0, size.0 as i32, size.1 as i32);
            gl.clear_color(0.0, 0.0, 0.0, 1.0);
            gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
        }
        self.draw_elevation(gl, &shifted);
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            gl.viewport(0, 0, viewport.0 as i32, viewport.1 as i32);
        }
        Ok(())
    }

    /// Draws the elevation above the base plane into the current frame buffer with the combined projection and
    /// modelview `pmv` (DepthImageRenderer::renderElevation): for the contour lines and the water's bathymetry.
    pub fn draw_elevation(&self, gl: &glow::Context, pmv: &Mat4) {
        let p = &self.elevation;
        p.bind(gl);
        p.texture(gl, "depthSampler", 0, glow::TEXTURE_RECTANGLE, self.depth_tex);
        p.vec4(gl, "basePlaneDic", self.base_plane_dic);
        p.vec4(gl, "weightDic", self.weight_dic);
        p.mat4(gl, "projectionModelviewDepthProjection", &geom::mul(pmv, &self.depth_projection));
        self.draw_grid(gl);
    }

    pub fn color_range(&self) -> (f64, f64) {
        self.color_range
    }

    fn surface_program(&mut self, gl: &glow::Context, contour: bool, water: bool, layers: bool) -> Result<usize, String> {
        if let Some(i) = self.surface.iter().position(|(k, _)| *k == (contour, water, layers)) {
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
            pieces.push(gl::shader_source(&self.shaders, "SurfaceAddWaterColor.fs")?);
        }
        let vs = gl::shader_source(&self.shaders, "Surface.vs")?;
        let fs = gl::shader_source(&self.shaders, "Surface.fs")?;
        let mut fragment: Vec<&str> = vec![gl::GLSL_VERSION, &defines];
        fragment.extend(pieces.iter().map(String::as_str));
        fragment.push(&fs);
        let p = Program::new(gl, "Surface", &[gl::GLSL_VERSION, &defines, &vs], &fragment)?;
        self.surface.push(((contour, water, layers), p));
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
        let i = self.surface_program(gl, contour_factor.is_some(), water.is_some(), layers.is_some())?;
        let p = &self.surface[i].1;
        p.bind(gl);
        p.texture(gl, "depthSampler", 0, glow::TEXTURE_RECTANGLE, self.depth_tex);
        p.mat4(gl, "depthProjection", &self.depth_projection);
        p.vec4(gl, "heightColorMapPlaneEq", self.height_plane_eq);
        p.texture(gl, "heightColorMapSampler", 1, glow::TEXTURE_1D, self.colormap_tex);
        if let (Some(f), Some(c)) = (contour_factor, &self.contour) {
            p.texture(gl, "pixelCornerElevationSampler", 2, glow::TEXTURE_RECTANGLE, c.texture);
            p.float(gl, "contourLineFactor", f);
        }
        if let Some(wl) = water {
            p.mat4(gl, "waterTransform", &wl.transform);
            for (unit, name, t) in [(3, "bathymetrySampler", wl.bathymetry), (4, "snowSampler", wl.snow), (5, "quantitySampler", wl.quantity)] {
                // set_linear binds on the active unit, so the texture must be on its own unit first.
                p.texture(gl, name, unit, glow::TEXTURE_RECTANGLE, t);
                gl::set_linear(gl, t, true);
            }
            p.vec2(gl, "waterCellSize", wl.cell_size);
            p.float(gl, "waterOpacity", wl.opacity);
            p.float(gl, "waterAnimationTime", wl.animation_time);
            p.vec3(gl, "waterColor", wl.color);
            p.vec3(gl, "waterReflectionColor", wl.reflection_color);
        }
        if let Some(l) = layers {
            p.mat4(gl, "layerTransform", &l.transform);
            p.texture(gl, "layerSampler", 6, glow::TEXTURE_2D_ARRAY, l.texture);
            p.vec2(gl, "layerSize", l.size);
            p.int(gl, "layerCount", l.params.len() as i32);
            p.vec4s(gl, "layerParams", &l.params);
        }
        p.mat4(gl, "projectionModelviewDepthProjection", &geom::mul(pmv, &self.depth_projection));
        self.draw_grid(gl);
        unsafe { gl.active_texture(glow::TEXTURE0) };
        Ok(())
    }

    pub fn delete(&mut self, gl: &glow::Context) {
        if let Some(c) = self.contour.take() {
            c.fb.delete(gl);
            unsafe { gl.delete_texture(c.texture) };
        }
        for (_, p) in self.surface.drain(..) {
            p.delete(gl);
        }
        self.elevation.delete(gl);
        self.mesh.delete(gl);
        unsafe {
            gl.delete_texture(self.depth_tex);
            gl.delete_texture(self.colormap_tex);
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
}
