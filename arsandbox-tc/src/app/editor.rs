// AR Sandbox TC: the look editor, a window of its own beside the sandbox (key E, or --editor). Changes show on the
// sand at once: worlds, sand colours, contour lines, water colours and animation layers. "Save world" keeps them.
// Copyright (C) 2026 the AR Sandbox TC authors.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use super::{bindings, Sandbox, Win, ACTIONS};
use crate::colormap::{ColorMap, Stop};
use crate::gl::glow;
use crate::layers::{Blend, Layer, MAX_LAYERS};
use crate::world::{self, World};
use egui::{Color32, ComboBox, DragValue, RichText, Slider, Ui};
use glow::HasContext;
use glutin::context::PossiblyCurrentGlContext;
use glutin::display::{GetGlDisplay, GlDisplay};
use glutin::surface::{GlSurface, Surface, SurfaceAttributesBuilder, SwapInterval, WindowSurface};
use glutin_winit::GlWindow;
use std::num::NonZeroU32;
use winit::event::WindowEvent;
use winit::event_loop::ActiveEventLoop;
use winit::window::{Window, WindowLevel};

/// The editor's width in points; its height follows what it shows, up to most of the screen.
const WIDTH: f32 = 480.0;

pub(super) struct Editor {
    form: Form,
    /// None: drawn over the sand in the sandbox's window, as one screen cannot keep a window of its own on top
    /// (Wayland lets no program do that).
    own: Option<Own>,
}

/// Dropped in this order: the window goes last, after the GL surface on it.
struct Own {
    egui: egui_glow::EguiGlow,
    surface: Surface<WindowSurface>,
    window: Window,
}

/// What the editor remembers between frames.
#[derive(Default)]
struct Form {
    name: String,
    label: String,
    /// The colours being edited, and the colour map they were read from.
    stops: Vec<Stop>,
    stops_of: Option<String>,
    animations: Vec<String>,
    message: String,
    /// The control setting waiting for a press to add to it.
    capturing: Option<&'static str>,
    controls_message: String,
}

fn blend_text(b: Blend) -> (&'static str, &'static str) {
    match b {
        Blend::Add => ("Add light", "Adds the pattern's light: for glowing patterns."),
        Blend::Screen => ("Screen", "Lightens the sand, more gently than add."),
        Blend::Mix => ("Replace", "Paints the pattern over the sand colours."),
        Blend::Multiply => ("Darken", "Multiplies: for shadow patterns."),
        Blend::Portal => ("Portal", "Bright parts of the pattern become windows onto it."),
        Blend::SoftLight => ("Soft light", "Relights and tints the sand, keeping its colours readable."),
        Blend::Warp => ("Warp colours", "Bends the sand colour bands along the pattern."),
    }
}

impl Editor {
    /// Over the sand when the sandbox fills the only screen, else in a window of its own.
    pub(super) fn open(el: &ActiveEventLoop, win: &Win, s: &Sandbox) -> Result<Editor, String> {
        let mut form = Form::default();
        form.shown(s);
        form.reload_animations(s);
        let own = match win.window.fullscreen().is_some() && el.available_monitors().count() < 2 {
            true => None,
            false => Some(Own::open(el, win)?),
        };
        Ok(Editor { form, own })
    }

    pub(super) fn window_id(&self) -> Option<winit::window::WindowId> {
        self.own.as_ref().map(|o| o.window.id())
    }

    /// A key, mouse button or controller button pressed: taken when Controls waits for one, true then.
    pub(super) fn capture(&mut self, input: &str, s: &mut Sandbox) -> bool {
        let Some(setting) = self.form.capturing.take() else { return false };
        self.form.controls_message = bind(&mut s.settings, setting, input);
        true
    }

    pub(super) fn over_sand(&self) -> bool {
        self.own.is_none()
    }

    /// Draws the editor over the sand, inside the sandbox's frame; false when it was closed.
    pub(super) fn draw_over_sand(&mut self, ui: &mut Ui, s: &mut Sandbox) -> bool {
        let mut open = true;
        // As tall as what it shows, up to the screen less its title bar and margins; scrolls beyond that.
        let tall = ui.ctx().content_rect().height() - 90.0;
        // Its own state for each screen height: egui never lets a window grow back once a smaller screen shrank it.
        let id = egui::Id::unique(("look editor", tall as i32));
        egui::Window::new("Look editor").id(id).open(&mut open).default_pos([16.0, 16.0]).auto_sized().show(ui.ctx(), |ui| {
            ui.set_max_width(WIDTH);
            egui::ScrollArea::vertical().max_height(tall).show(ui, |ui| self.form.show(ui, s));
        });
        open
    }

    /// Handles one event of the editor's own window: whether it is to close, and whether the editor took the event.
    pub(super) fn event(&mut self, win: &Win, event: &WindowEvent) -> (bool, bool) {
        self.own.as_mut().map_or((false, false), |o| o.event(win, event))
    }

    /// Draws the editor's own window, if it has one.
    pub(super) fn draw(&mut self, win: &Win, s: &mut Sandbox) {
        if let Some(o) = self.own.as_mut() {
            o.draw(win, s, &mut self.form);
        }
    }

    /// Frees the editor's GL objects; the sandbox's context is current.
    pub(super) fn close(self) {
        if let Some(mut o) = self.own {
            o.egui.destroy();
        }
    }
}

impl Own {
    /// Opens the editor's window on the sandbox's own GL context, so both draw with the same textures.
    fn open(el: &ActiveEventLoop, win: &Win) -> Result<Own, String> {
        let attrs = Window::default_attributes()
            .with_title("AR Sandbox TC: look editor")
            .with_inner_size(winit::dpi::LogicalSize::new(WIDTH, 600.0))
            .with_resizable(false)
            .with_window_level(WindowLevel::AlwaysOnTop);
        let window = glutin_winit::finalize_window(el, attrs, &win.config).map_err(|e| format!("The editor window cannot open: {e}"))?;
        let surface_attrs = window.build_surface_attributes(SurfaceAttributesBuilder::new()).map_err(|e| e.to_string())?;
        let surface = unsafe { win.config.display().create_window_surface(&win.config, &surface_attrs) }.map_err(|e| e.to_string())?;
        win.context.make_current(&surface).map_err(|e| e.to_string())?;
        let egui = egui_glow::EguiGlow::new(el, win.gl.clone(), None, Some(window.scale_factor() as f32), false);
        win.context.make_current(&win.surface).map_err(|e| e.to_string())?;
        Ok(Own { egui, surface, window })
    }

    fn event(&mut self, win: &Win, event: &WindowEvent) -> (bool, bool) {
        match event {
            WindowEvent::CloseRequested => return (true, false),
            WindowEvent::Resized(size) => {
                if let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) {
                    self.surface.resize(&win.context, w, h);
                }
            }
            _ => {}
        }
        (false, self.egui.on_window_event(&self.window, event).consumed)
    }

    /// Draws the editor into its window, then makes the sandbox's window current again.
    fn draw(&mut self, win: &Win, s: &mut Sandbox, form: &mut Form) {
        if let Err(e) = win.context.make_current(&self.surface) {
            crate::log::warn(&format!("Cannot draw the editor: {e}"));
            return;
        }
        // The sandbox's own swap waits for the screen; this one must not wait a second time. Set on every draw, both
        // ways, as some drivers (WGL) keep one interval per context, not per window.
        let _ = self.surface.set_swap_interval(&win.context, SwapInterval::DontWait);
        let size = self.window.inner_size();
        let gl = &win.gl;
        unsafe {
            gl.viewport(0, 0, size.width as i32, size.height as i32);
            gl.disable(glow::FRAMEBUFFER_SRGB);
            gl.disable(glow::DEPTH_TEST);
            gl.clear_color(0.1, 0.1, 0.1, 1.0);
            gl.clear(glow::COLOR_BUFFER_BIT);
        }
        let mut content = 0.0;
        self.egui.run(&self.window, |ui| {
            egui::CentralPanel::default().show(ui, |ui| content = egui::ScrollArea::vertical().show(ui, |ui| form.show(ui, s)).content_size.y);
        });
        self.egui.paint(&self.window);
        // The window's height follows the content (and the panel's margins), up to most of its screen.
        let screen = self.window.current_monitor().map_or(f32::MAX, |m| m.size().to_logical::<f32>(m.scale_factor()).height * 0.85);
        let want = (content + 2.0 * 8.0).min(screen).ceil();
        let now = self.window.inner_size().to_logical::<f32>(self.window.scale_factor()).height;
        if (want - now).abs() > 1.0 {
            let _ = self.window.request_inner_size(winit::dpi::LogicalSize::new(WIDTH, want));
        }
        if let Err(e) = self.surface.swap_buffers(&win.context) {
            crate::log::warn(&format!("Cannot show the editor: {e}"));
        }
        if let Err(e) = win.context.make_current(&win.surface) {
            crate::log::warn(&format!("Cannot go back to the sandbox's window: {e}"));
        }
        let _ = win.surface.set_swap_interval(&win.context, win.interval);
        unsafe {
            if win.srgb {
                gl.enable(glow::FRAMEBUFFER_SRGB);
            }
            gl.disable(glow::BLEND);
            gl.disable(glow::SCISSOR_TEST);
            gl.enable(glow::DEPTH_TEST);
            gl.clear_color(0.0, 0.0, 0.0, 1.0);
        }
    }
}

impl Form {
    /// Takes the shown world's name and label for saving.
    fn shown(&mut self, s: &Sandbox) {
        if let Some(name) = &s.world {
            self.name = name.clone();
            self.label = s.worlds().into_iter().find(|(n, _)| n == name).and_then(|(_, p)| World::load(&p).ok()).map(|w| w.label).unwrap_or_default();
        }
    }

    fn reload_animations(&mut self, s: &Sandbox) {
        self.animations = world::named_files(&s.animation_dirs, "fs").into_iter().map(|(n, _)| n).collect();
    }

    fn show(&mut self, ui: &mut Ui, s: &mut Sandbox) {
        self.world(ui, s);
        ui.separator();
        self.colors(ui, s);
        ui.separator();
        self.water(ui, s);
        ui.separator();
        self.layers(ui, s);
        ui.separator();
        self.controls(ui, s);
    }

    fn world(&mut self, ui: &mut Ui, s: &mut Sandbox) {
        ui.heading("World");
        let mut result = None;
        let mut pick = None;
        ui.horizontal(|ui| {
            if ui.button("Previous").clicked() {
                result = Some(s.step_world(-1));
            }
            let shown = s.world.clone().unwrap_or_else(|| "(none)".into());
            ComboBox::from_id_salt("world").selected_text(shown).width(220.0).show_ui(ui, |ui| {
                for (n, p) in s.worlds() {
                    if ui.selectable_label(s.world.as_deref() == Some(n.as_str()), &n).clicked() {
                        pick = Some((n, p));
                    }
                }
            });
            if ui.button("Next").clicked() {
                result = Some(s.step_world(1));
            }
        });
        if let Some((n, p)) = pick {
            result = Some(s.show_world(&n, &p));
        }
        if let Some(r) = result {
            self.message = match r {
                Ok(()) => String::new(),
                Err(e) => e,
            };
            self.shown(s);
        }
        egui::Grid::new("save").num_columns(2).show(ui, |ui| {
            ui.label("Name");
            ui.text_edit_singleline(&mut self.name);
            ui.end_row();
            ui.label("Label");
            ui.text_edit_singleline(&mut self.label);
            ui.end_row();
        });
        if ui.button("Save world").on_hover_text("Keeps what the sand shows now as a world in your own folder.").clicked() {
            self.message = match s.save_world(&self.name, &self.label) {
                Ok(p) => format!("Saved as {}", p.display()),
                Err(e) => e,
            };
        }
        if !self.message.is_empty() {
            ui.label(&self.message);
        }
    }

    fn colors(&mut self, ui: &mut Ui, s: &mut Sandbox) {
        ui.heading("Sand colours");
        let current = s.settings.height_color_map.clone();
        let mut chosen = None;
        ComboBox::from_id_salt("colour map").selected_text(&current).width(260.0).show_ui(ui, |ui| {
            let own = world::named_files(&[s.settings_dir.join("colormaps")], "cpt").into_iter().map(|(n, _)| format!("colormaps/{n}.cpt"));
            for n in s.color_maps.iter().cloned().chain(own) {
                if ui.selectable_label(n == current, &n).clicked() {
                    chosen = Some(n);
                }
            }
        });
        if let Some(n) = chosen {
            if let Err(e) = s.set("heightColorMap", &n) {
                self.message = e;
            }
        }
        if s.preview_stops.is_none() && self.stops_of.as_deref() != Some(s.settings.height_color_map.as_str()) {
            self.stops = s.color_stops().unwrap_or_default();
            self.stops_of = Some(s.settings.height_color_map.clone());
        }
        gradient(ui, &self.stops);
        let mut changed = false;
        egui::CollapsingHeader::new("Edit the colours").show(ui, |ui| {
            let mut remove = None;
            let n = self.stops.len();
            egui::Grid::new("stops").num_columns(3).show(ui, |ui| {
                for i in 0..n {
                    let lo = if i > 0 { self.stops[i - 1].0 } else { -1000.0 };
                    let hi = if i + 1 < n { self.stops[i + 1].0 } else { 1000.0 };
                    let (h, c) = &mut self.stops[i];
                    changed |= ui.add(DragValue::new(h).range(lo..=hi).speed(0.1).suffix(" cm")).changed();
                    changed |= ui.color_edit_button_rgb(c).changed();
                    if n > 2 && ui.small_button("Remove").clicked() {
                        remove = Some(i);
                    }
                    ui.end_row();
                }
            });
            if let Some(i) = remove {
                self.stops.remove(i);
                changed = true;
            }
            if n >= 2 && ui.button("Add a colour").on_hover_text("Adds a colour in the widest gap between two heights.").clicked() {
                let i = (1..n).max_by(|&a, &b| (self.stops[a].0 - self.stops[a - 1].0).total_cmp(&(self.stops[b].0 - self.stops[b - 1].0))).unwrap_or(1);
                let ((h0, c0), (h1, c1)) = (self.stops[i - 1], self.stops[i]);
                self.stops.insert(i, ((h0 + h1) / 2.0, std::array::from_fn(|k| (c0[k] + c1[k]) / 2.0)));
                changed = true;
            }
        });
        if changed {
            if let Err(e) = s.preview_colors(self.stops.clone()) {
                self.message = e;
            }
            // Edits, not a file's colours: read the file again once the sandbox drops them (another world or map).
            self.stops_of = None;
        }
        if s.preview_stops.is_some() {
            ui.label(RichText::new("Changed colours are kept when you save the world.").weak());
        }
        let mut lines = s.settings.use_contour_lines;
        let mut spacing = s.settings.contour_line_spacing;
        ui.horizontal(|ui| {
            if ui.checkbox(&mut lines, "Contour lines").changed() {
                let _ = s.set("useContourLines", if lines { "on" } else { "off" });
            }
            if ui.add_enabled(lines, Slider::new(&mut spacing, 0.5..=10.0).suffix(" cm apart")).changed() {
                let _ = s.set("contourLineSpacing", &spacing.to_string());
            }
        });
    }

    fn water(&mut self, ui: &mut Ui, s: &mut Sandbox) {
        ui.heading("Water");
        let set = |s: &mut Sandbox, name: &'static str, c: [f32; 3]| {
            let _ = s.set(name, &format!("{} {} {}", c[0], c[1], c[2]));
        };
        let rgb = |c: [f64; 3]| c.map(|x| x as f32);
        ui.horizontal(|ui| {
            let mut c = rgb(s.settings.water_color);
            ui.label("Colour");
            if ui.color_edit_button_rgb(&mut c).changed() {
                set(s, "waterColor", c);
            }
            let mut g = rgb(s.settings.water_reflection_color);
            ui.label("Glints");
            if ui.color_edit_button_rgb(&mut g).changed() {
                set(s, "waterReflectionColor", g);
            }
        });
        let mut opacity = s.settings.water_opacity;
        if ui.add(Slider::new(&mut opacity, 0.1..=20.0).logarithmic(true).text("Depth that hides the sand (per cm)")).changed() {
            let _ = s.set("waterOpacity", &opacity.to_string());
        }
        ui.label(RichText::new("Rain, drain, raising and digging the sand: see Controls, at the bottom.").weak());
        if let Some(c) = s.sculpt.as_mut().filter(|c| c.active()) {
            if ui.button("Undo the sculpting").clicked() {
                c.clear();
            }
        }
    }

    fn layers(&mut self, ui: &mut Ui, s: &mut Sandbox) {
        ui.heading("Animation layers");
        let range = s.terrain.color_range();
        let (mut swap, mut remove) = (None, None);
        let count = s.layers.len();
        for (i, l) in s.layers.iter_mut().enumerate() {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut l.on, "");
                    ComboBox::from_id_salt(format!("animation {i}")).selected_text(&l.animation).width(170.0).show_ui(ui, |ui| {
                        for n in &self.animations {
                            ui.selectable_value(&mut l.animation, n.clone(), n);
                        }
                    });
                    if ui.add_enabled(i > 0, egui::Button::new("Up")).clicked() {
                        swap = Some(i - 1);
                    }
                    if ui.add_enabled(i + 1 < count, egui::Button::new("Down")).clicked() {
                        swap = Some(i);
                    }
                    if ui.button("Remove").clicked() {
                        remove = Some(i);
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Blend");
                    ComboBox::from_id_salt(format!("blend {i}")).selected_text(blend_text(l.blend).0).show_ui(ui, |ui| {
                        for b in Blend::ALL {
                            let (name, help) = blend_text(b);
                            ui.selectable_value(&mut l.blend, b, name).on_hover_text(help);
                        }
                    });
                });
                ui.add(Slider::new(&mut l.opacity, 0.0..=1.0).text("Opacity"));
                ui.add(Slider::new(&mut l.speed, 0.0..=4.0).text("Speed"));
                ui.horizontal(|ui| {
                    let mut band = l.heights.is_some();
                    if ui.checkbox(&mut band, "Only between").changed() {
                        l.heights = band.then_some([range.0, range.1]);
                    }
                    if let Some([lo, hi]) = &mut l.heights {
                        let (low_max, high_min) = (*hi, *lo);
                        ui.add(DragValue::new(lo).range(-1000.0..=low_max).speed(0.1).suffix(" cm"));
                        ui.label("and");
                        ui.add(DragValue::new(hi).range(high_min..=1000.0).speed(0.1).suffix(" cm"));
                    }
                });
            });
        }
        if let Some(i) = swap {
            s.layers.swap(i, i + 1);
        }
        if let Some(i) = remove {
            s.layers.remove(i);
        }
        ui.horizontal(|ui| {
            let full = s.layers.len() >= MAX_LAYERS;
            ui.add_enabled_ui(!full, |ui| {
                ComboBox::from_id_salt("add layer").selected_text("Add a layer").width(170.0).show_ui(ui, |ui| {
                    for n in &self.animations {
                        if ui.selectable_label(false, n).clicked() {
                            s.layers.push(Layer::new(n));
                        }
                    }
                });
            });
            if ui.button("Reload animations").on_hover_text("Reads the animation files again, after you change one.").clicked() {
                if let Some(g) = s.layer_gpu.as_mut() {
                    g.reload(&s.gl);
                }
                s.layer_errors.clear();
                self.reload_animations(s);
            }
        });
        if s.layer_gpu.is_none() {
            ui.colored_label(Color32::LIGHT_RED, "This PC's graphics cannot draw animation layers.");
        }
        for e in &s.layer_errors {
            ui.colored_label(Color32::LIGHT_RED, e);
        }
        ui.label(RichText::new(format!("Your own animations: put .fs files in {}", s.animation_dirs[0].display())).weak());
    }
}

impl Form {
    /// Every action and the keys, mouse buttons and controller buttons that do it; Add waits for a press.
    fn controls(&mut self, ui: &mut Ui, s: &mut Sandbox) {
        egui::CollapsingHeader::new(RichText::new("Controls").heading()).id_salt("controls").show(ui, |ui| {
            egui::Grid::new("controls").num_columns(2).striped(true).show(ui, |ui| {
                for (setting, label, _) in ACTIONS {
                    ui.label(label);
                    ui.horizontal_wrapped(|ui| {
                        let value = s.settings.get(setting).unwrap_or_default();
                        let list: Vec<&str> = bindings(&value).collect();
                        for b in &list {
                            // The last one stays: an action with none could not be brought back without the file.
                            let remove = ui.add_enabled(list.len() > 1, egui::Button::new(format!("{b}  ×")).small()).on_hover_text("Click to remove");
                            if remove.clicked() {
                                let rest = list.iter().filter(|o| o != &b).copied().collect::<Vec<_>>().join(", ");
                                let _ = s.settings.set(setting, &rest);
                            }
                        }
                        if self.capturing == Some(setting) {
                            ui.label(RichText::new("Press it now…").strong());
                            if ui.small_button("Cancel").clicked() {
                                self.capturing = None;
                            }
                        } else {
                            let add = ui.small_button("Add").on_hover_text("Then press a key, a mouse button over the sand, or a controller button");
                            if add.clicked() {
                                // Unfocused, or Space or Enter as the new control would press Add again.
                                add.surrender_focus();
                                self.capturing = Some(setting);
                                self.controls_message.clear();
                            }
                        }
                    });
                    ui.end_row();
                }
            });
            ui.horizontal(|ui| {
                if ui.button("Save controls").on_hover_text("Keeps them for the next start, in the settings file.").clicked() {
                    let values: Vec<(&str, String)> = ACTIONS.iter().map(|(n, ..)| (*n, s.settings.get(n).unwrap_or_default())).collect();
                    self.controls_message = match crate::settings::save_values(&s.settings_file, &values) {
                        Ok(()) => format!("Saved in {}", s.settings_file.display()),
                        Err(e) => format!("Cannot save the controls: {e}"),
                    };
                }
                if ui.button("Default controls").clicked() {
                    let defaults = crate::settings::Settings::default();
                    for (n, ..) in ACTIONS {
                        let _ = s.settings.set(n, &defaults.get(n).unwrap_or_default());
                    }
                    self.controls_message = "Back to the default controls; Save controls keeps them.".into();
                }
            });
            if !self.controls_message.is_empty() {
                ui.label(&self.controls_message);
            }
        });
    }
}

/// Adds `input` to the action's list. Another action that has it gives it up, unless it is that action's only one.
fn bind(s: &mut crate::settings::Settings, setting: &str, input: &str) -> String {
    let label = |n: &str| ACTIONS.iter().find(|a| a.0 == n).map_or("", |a| a.1);
    let same = |b: &&str| b.eq_ignore_ascii_case(input);
    let lists: Vec<(&str, String)> = ACTIONS.iter().map(|(n, ..)| (*n, s.get(n).unwrap_or_default())).collect();
    let holder = lists.iter().find(|(_, v)| bindings(v).any(|b| same(&b)));
    match holder {
        Some((n, _)) if *n == setting => return format!("{input} already does that."),
        Some((n, v)) if bindings(v).count() == 1 => return format!("{input} is the only control for \"{}\": give it another one first.", label(n)),
        _ => {}
    }
    let mut note = format!("{input}: {}.", label(setting));
    if let Some((n, v)) = holder {
        let _ = s.set(n, &bindings(v).filter(|b| !same(b)).collect::<Vec<_>>().join(", "));
        note += &format!(" It no longer does \"{}\".", label(n));
    }
    let own = &lists.iter().find(|(n, _)| *n == setting).expect("an action").1;
    let _ = s.set(setting, &bindings(own).chain([input]).collect::<Vec<_>>().join(", "));
    note
}

/// The colours as a bar, lowest height on the left.
fn gradient(ui: &mut Ui, stops: &[Stop]) {
    let Ok(map) = ColorMap::from_stops(stops) else { return };
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width().min(400.0), 18.0), egui::Sense::hover());
    let n = map.entries.len();
    for (i, c) in map.entries.iter().enumerate() {
        let x0 = rect.left() + rect.width() * i as f32 / n as f32;
        let x1 = rect.left() + rect.width() * (i + 1) as f32 / n as f32;
        let r = egui::Rect::from_min_max(egui::pos2(x0, rect.top()), egui::pos2(x1 + 0.5, rect.bottom()));
        let color = Color32::from_rgb((c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8);
        ui.painter().rect_filled(r, 0.0, color);
    }
    ui.label(RichText::new(format!("{} cm to {} cm", map.min, map.max)).weak());
}

#[cfg(test)]
mod tests {
    use super::bind;
    use crate::settings::Settings;

    #[test]
    fn binding_moves_an_input_unless_it_is_the_last_one() {
        let mut s = Settings::default();
        assert_eq!(bind(&mut s, "keyNextWorld", "MouseMiddle"), "MouseMiddle: Next world. It no longer does \"Show or hide the editor\".");
        assert_eq!((s.key_next_world.as_str(), s.key_editor.as_str()), ("PageDown, MouseMiddle", "E"));
        assert!(bind(&mut s, "keyRaiseSand", "MouseRight").contains("only control"));
        assert_eq!((s.key_raise_sand.as_str(), s.key_dig_sand.as_str()), ("MouseLeft", "MouseRight"));
        assert!(bind(&mut s, "keyNextWorld", "pagedown").contains("already"));
    }
}
