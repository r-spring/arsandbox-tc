// AR Sandbox TC: publish the sandbox's appearance and grids to remote viewers.
// Copyright (C) 2026 the AR Sandbox TC authors. GPL 2 or later. See COPYING.

use crate::boxlayout::BoxLayout;
use crate::gl::glow;
use crate::log;
use crate::remote::readback::{self, AsyncReadback};
use crate::remote::server::{RawGridUpdate, RemoteServer};
use crate::remote::{LookState, QuantRange, ViewerPose};
use crate::settings::Settings;
use crate::terrain::Terrain;
use crate::water::Water;
use std::net::SocketAddr;

pub(super) struct RemotePublisher {
    server: RemoteServer,
    readback: AsyncReadback,
    look: LookCache,
}

impl RemotePublisher {
    pub(super) fn start(
        gl: &glow::Context, addr: SocketAddr, fps: u32, s: &Settings,
        layout: &BoxLayout, elevation: (f64, f64), water: Option<&Water>,
    ) -> Result<Self, String> {
        let grid_size = water.map_or((s.water_table_size[0] as usize, s.water_table_size[1] as usize), Water::size);
        let cell_size = match water {
            Some(w) => w.cell_size(),
            None => readback::box_geometry(layout, grid_size, elevation)?.0,
        };
        let quant = QuantRange::with_margin(elevation.0 as f32, elevation.1 as f32);
        let fps = fps.clamp(1, 60) as f32;
        let has_water = water.is_some_and(Water::has_water);
        let server = RemoteServer::start(addr, grid_size, cell_size, quant, fps, has_water)?;
        let readback = AsyncReadback::new(gl, grid_size, layout, elevation, water.is_some())?;
        super::say(&format!("REMOTEPORT {}", server.port()));
        log::info(&format!("3D remote streaming listening on {} ({}x{} @ {:.0} fps)", server.addr(), grid_size.0, grid_size.1, fps));
        Ok(Self { server, readback, look: LookCache::default() })
    }

    pub(super) fn mark_sand_changed(&mut self) {
        self.readback.mark_sand_changed();
    }

    pub(super) fn viewer_poses(&self) -> Vec<ViewerPose> {
        self.server.viewer_poses()
    }

    pub(super) fn publish(
        &mut self, gl: &glow::Context, terrain: &Terrain, water: Option<&Water>,
        settings: &Settings, app_time_ms: u64, force_sync: bool,
    ) {
        // Keep the initial look ready for new viewers even when capture is idle.
        if let Some(look) = self.look.changed(settings, terrain.color_map_version(), terrain.color_range(), terrain.color_lut_rgb()) {
            self.server.update_look(&look);
        }
        if self.server.should_capture(force_sync) {
            if let Some(captured) = self.readback.capture(gl, terrain, water, force_sync) {
                self.server.submit_grids(RawGridUpdate {
                    app_time_ms,
                    bathymetry: captured.bathymetry,
                    water_level: captured.water_level,
                    has_water: captured.has_water,
                });
            }
        }
    }

    pub(super) fn shutdown(self, gl: &glow::Context) {
        drop(self.server);
        self.readback.delete(gl);
    }
}

#[derive(Default)]
struct LookCache {
    // Compare at wire precision. Terrain's version represents the LUT so the cached vector stays empty.
    last: Option<(u64, LookState)>,
}

impl LookCache {
    fn changed(&mut self, s: &Settings, version: u64, (cmin, cmax): (f64, f64), lut: &[u8]) -> Option<LookState> {
        let rgb = |c: [f64; 3]| c.map(|x| x as f32);
        let next = LookState {
            use_contour_lines: s.use_contour_lines,
            contour_spacing: s.contour_line_spacing as f32,
            water_opacity: s.water_opacity as f32,
            water_color: rgb(s.water_color),
            water_reflection_color: rgb(s.water_reflection_color),
            color_min: cmin as f32,
            color_max: cmax as f32,
            lut_rgb: Vec::new(),
        };
        let key = (version, next);
        if self.last.as_ref() == Some(&key) {
            return None;
        }
        let (_, state) = self.last.insert(key);
        Some(LookState { lut_rgb: lut.to_vec(), ..state.clone() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publishes_only_visible_changes_and_replaces_the_palette() {
        let mut cache = LookCache::default();
        let mut s = Settings { contour_line_spacing: 1.5, water_opacity: 0.5, ..Settings::default() };
        let range = (-1.0, 1.0);
        let lut = &[1, 2, 3];
        assert_eq!(cache.changed(&s, 1, range, lut).unwrap().contour_spacing, 1.5);
        assert!(cache.changed(&s, 1, range, lut).is_none());
        s.contour_line_spacing = 2.0;
        assert_eq!(cache.changed(&s, 1, range, lut).unwrap().contour_spacing, 2.0);
        s.water_opacity = 0.75;
        let look = cache.changed(&s, 1, range, lut).unwrap();
        assert_eq!(look.water_opacity, 0.75);
        assert_eq!(look.lut_rgb, lut);
        s.water_opacity += f64::EPSILON;
        assert!(cache.changed(&s, 1, range, lut).is_none());
        assert_eq!(cache.changed(&s, 2, range, &[4, 5, 6]).unwrap().lut_rgb, [4, 5, 6]);
    }
}
