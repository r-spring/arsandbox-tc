// AR Sandbox TC: the settings (part 6, program shell). Every setting is declared once, in TABLE; the file
// sandbox.toml, `get`, `set` and the range checks all come from it.
// Copyright (C) 2026 the AR Sandbox TC authors. Names, defaults and scaling follow Sandbox.cpp and etc/SARndbox.cfg
// of the AR Sandbox (Oliver Kreylos, GPL 2 or later) and its fork; where the two disagree, the shipped file wins.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use serde::{Deserialize, Serialize};
use std::io::{self, Write};
use std::path::Path;
use toml::Value;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Bool,
    Int,
    Float,
    /// Two numbers, low then high.
    Interval,
    /// Two whole numbers, width then height.
    Size,
    /// A plane `nx ny nz offset` in camera space, as `-hmp` takes it.
    Plane,
    /// Red, green and blue, each 0 to 1.
    Color,
    Text,
    /// One of the words; a word ending in `:` stands for itself followed by any text.
    Choice(&'static [&'static str]),
    /// A depth source as `--source` takes it: a kind from `depth::KINDS`, then `:` and its argument if it has one.
    Source,
}

#[derive(Debug)]
pub struct Def {
    pub name: &'static str,
    pub kind: Kind,
    /// The range of each number.
    pub min: f64,
    pub max: f64,
    /// In the form `set` takes; empty for a setting that is not set unless given.
    pub default: &'static str,
    pub unit: &'static str,
    pub help: &'static str,
}

#[allow(clippy::too_many_arguments)]
const fn d(
    name: &'static str,
    kind: Kind,
    min: f64,
    max: f64,
    default: &'static str,
    unit: &'static str,
    help: &'static str,
) -> Def {
    Def { name, kind, min, max, default, unit, help }
}

const INF: f64 = f64::INFINITY;
use Kind::*;

/// Every setting of this version: name, kind, range, default, unit, help.
pub const TABLE: &[Def] = &[
    // The depth filter (part 2); the defaults are Sandbox.cpp's, not the filter class's own.
    d("numAveragingSlots", Int, 1.0, 100.0, "30", "frames", "Depth frames averaged per pixel."),
    d("minNumSamples", Int, 1.0, 100.0, "10", "frames", "Valid samples a pixel needs to count as stable."),
    d("maxVariance", Int, 0.0, 100.0, "2", "raw depth units squared", "Largest variance of a stable pixel."),
    d("hysteresis", Float, 0.0, 10.0, "0.1", "raw depth units", "Smallest change that moves a stable pixel."),
    d("elevationRange", Interval, -1000.0, 1000.0, "-1000 1000", "cm", "Elevations that count as sand; cut to the colour map's range."),
    // shortcut: fixed at 100; the C++ program also scales the box, the camera, the colour map and the projector by
    // it (Sandbox.cpp:1347-1380). Port that before allowing other values.
    d("scaleFactor", Float, 100.0, 100.0, "100", "percent", "Size of the box's units: 100, centimetres, in this version."),
    // The water (part 4).
    d("waterTableSize", Size, 16.0, 4096.0, "320 240", "cells", "Width and height of the water grid (320 240 default for fast L2-resident physics; 640 480 for full reference detail)."),
    d("waterSolver", Choice(&["auto", "compute", "fragment", "eco", "reference"]), 0.0, 0.0, "auto", "", "Water physics backend: auto (GL 4.3+ compute else fragment), compute, fragment, eco (fast local inertial), or reference (original parity)."),
    d("waterLook", Choice(&["realistic", "classic"]), 0.0, 0.0, "realistic", "", "Water surface shading: realistic (bicubic upsampling, flow ripples, caustics, foam, Beer-Lambert depth) or classic (original flat tint + glint)."),
    d("waterSpeed", Float, 0.0, 10.0, "1", "simulated seconds per second", "Speed of the water; 0 at start leaves the water out."),
    d("waterMaxSteps", Int, 0.0, 200.0, "30", "steps", "Most simulation sub-steps per frame."),
    d("waterMinTimeStep", Float, 0.0, 1.0, "0", "s", "Smallest sub-step; 0 lets the simulation choose."),
    d("waterAmortizeCfl", Bool, 0.0, 0.0, "true", "", "Measure the safe step once per frame and use 0.8 of it after (faster)."),
    d("waterEdgeWalls", Bool, 0.0, 0.0, "true", "", "Walls at the box edges, so water pools instead of running off."),
    // WaterTable2's attenuation 127/128 is the C++ default; the command and this setting give 1 minus it.
    d("waterAttenuation", Float, 0.001, 1.0, "0.0078125", "", "Damping of the water's flow."),
    d("evaporationRate", Float, -10.0, 10.0, "0", "cm/s", "Water added everywhere per second; negative takes it away."),
    d("snowLine", Float, -1000.0, 1000.0, "1000", "cm", "Elevation above which water turns to snow."),
    d("snowMelt", Float, 0.0, 10.0, "0.0625", "cm/s", "How fast snow melts."),
    d("rainStrength", Float, 0.0, 10.0, "0.25", "cm/s", "Rain and drying under the pointer (keys R and F)."),
    d("globalWaterAddRate", Float, 0.0, 10.0, "0.25", "cm/s", "Rain everywhere while key 1 is held."),
    d("globalWaterDrainRate", Float, 0.0, 10.0, "2", "cm/s", "Drain everywhere while key 2 is held."),
    d("rainElevationRange", Interval, -1000.0, 1000.0, "-1000 1000", "cm", "Elevations where rain falls."),
    d("waterOpacity", Float, 0.0, 100.0, "2", "per cm", "How fast deeper water hides the sand."),
    // Today 3 x Vrui's pick distance: 2 x 0.5 x uiFontTextHeight 0.6 inches, times boxSize/displaySize
    // (78.62 cm / 13.75 in for etc/BoxLayout.txt), so 3 x 0.6 x 5.718 = 10.29 cm on the exhibit.
    d("waterColor", Color, 0.0, 1.0, "0 0 1", "red green blue, 0 to 1", "Colour of the water."),
    d("waterReflectionColor", Color, 0.0, 1.0, "1 1 1", "red green blue, 0 to 1", "Colour of the glints on the water."),
    d("rainRadius", Float, 0.5, 100.0, "10.3", "cm", "Radius of the rain disc under the pointer."),
    // The terrain picture (part 3).
    d("heightColorMap", Text, 0.0, 0.0, "HeightColorMap.cpt", "", "Colour map: a file in the colour map folders, or a full path."),
    d("heightMapPlane", Plane, -INF, INF, "", "", "Plane nx ny nz offset to colour heights from instead of the base plane; not set by default."),
    d("useContourLines", Bool, 0.0, 0.0, "true", "", "Draw contour lines."),
    d("contourLineSpacing", Float, 0.1, 100.0, "2", "cm", "Height between contour lines."),
    d("world", Text, 0.0, 0.0, "", "", "World to start with: a world file's name without .toml; not set by default."),
    d("colorMode", Choice(&["auto", "srgb", "plain"]), 0.0, 0.0, "auto", "", "Gamma-corrected (srgb) or plain colours; auto is srgb when the screen offers it."),
    // Files, by name in the settings folder or as a full path.
    d("boxLayoutFile", Text, 0.0, 0.0, "BoxLayout.txt", "", "The box layout."),
    d("projectorMatrixFile", Text, 0.0, 0.0, "ProjectorMatrix.dat", "", "The projector calibration."),
    // The camera (part 1).
    d("source", Source, 0.0, 0.0, "kinect", "", "Depth source: kinect (or kinect:1 for the second), synthetic:<scene>, file:<stream prefix>."),
    d("smoothDepth", Bool, 0.0, 0.0, "true", "", "The camera's own depth smoothing; on is how the C++ program runs."),
    // The program shell (part 6). 7263 spells SAND on a phone keypad.
    d("controlPort", Int, 1024.0, 65535.0, "7263", "", "Port on 127.0.0.1 for commands; it also stops a second sandbox from starting."),
    d("projectorScreen", Text, 0.0, 0.0, "", "", "Name of the projector's screen; not set until the set-up chooses one."),
    d("pointerHideSeconds", Float, 0.5, 3600.0, "5", "s", "Time without movement before the mouse pointer hides."),
    // The controls: each a list of keys, mouse buttons (MouseLeft, MouseMiddle, MouseBack...) and controller buttons
    // (Pad button 1, Pad left...), separated by commas. The look editor's Controls section sets them by a press.
    d("keyRain", Text, 0.0, 0.0, "1", "", "Held for rain everywhere."),
    d("keyDrain", Text, 0.0, 0.0, "2", "", "Held to drain everywhere."),
    d("keyRainAtPointer", Text, 0.0, 0.0, "R", "", "Held for rain under the pointer."),
    d("keyDryAtPointer", Text, 0.0, 0.0, "F", "", "Held to dry under the pointer."),
    d("keyQuit", Text, 0.0, 0.0, "Escape", "", "Quits."),
    d("keyPreviousColorMap", Text, 0.0, 0.0, "3", "", "The previous colour map."),
    d("keyNextColorMap", Text, 0.0, 0.0, "4", "", "The next colour map."),
    d("keyPreviousWorld", Text, 0.0, 0.0, "PageUp", "", "The previous world."),
    d("keyNextWorld", Text, 0.0, 0.0, "PageDown", "", "The next world."),
    d("keyEditor", Text, 0.0, 0.0, "E, MouseMiddle", "", "Shows or hides the look editor."),
    d("keyRaiseSand", Text, 0.0, 0.0, "MouseLeft", "", "Held to raise the sand under the pointer."),
    d("keyDigSand", Text, 0.0, 0.0, "MouseRight", "", "Held to dig the sand under the pointer."),
    // The set-up (part 5).
    d("discRadius", Float, 1.0, 50.0, "6", "cm", "Radius of the disc held up in the projector calibration."),
    d("gridSize", Size, 2.0, 16.0, "4 3", "points", "Crosshair positions across and down in the projector calibration."),
    // Remote 3D streaming (server side; connects with `arsandbox-tc --client <host[:port]>`).
    d("remoteEnabled", Bool, 0.0, 0.0, "false", "", "Stream the 3D sandbox grids over TCP when the sandbox starts."),
    d("remotePort", Int, 1024.0, 65535.0, "26000", "", "TCP port for 3D remote streaming (matches original SARndbox -remote)."),
    d("remoteFps", Int, 1.0, 60.0, "20", "frames/s", "Maximum rate at which 3D grid updates are captured and sent."),
    d("showRemoteViewers", Bool, 0.0, 0.0, "false", "", "Show a faint blue disc on the sand beneath connected remote 3D viewers."),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ColorMode {
    Auto,
    Srgb,
    Plain,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WaterSolver {
    #[default]
    Auto,
    Compute,
    Fragment,
    Eco,
    Reference,
}

impl WaterSolver {
    pub const ALL: [WaterSolver; 5] = [WaterSolver::Auto, WaterSolver::Compute, WaterSolver::Fragment, WaterSolver::Eco, WaterSolver::Reference];

    pub fn as_str(self) -> &'static str {
        match self {
            WaterSolver::Auto => "auto",
            WaterSolver::Compute => "compute",
            WaterSolver::Fragment => "fragment",
            WaterSolver::Eco => "eco",
            WaterSolver::Reference => "reference",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WaterLookMode {
    #[default]
    Realistic,
    Classic,
}

impl WaterLookMode {
    pub const ALL: [WaterLookMode; 2] = [WaterLookMode::Realistic, WaterLookMode::Classic];

    pub fn as_str(self) -> &'static str {
        match self {
            WaterLookMode::Realistic => "realistic",
            WaterLookMode::Classic => "classic",
        }
    }
}

/// The settings as typed values. Field names are TABLE's names in snake case; TABLE holds everything else.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Settings {
    pub num_averaging_slots: u32,
    pub min_num_samples: u32,
    pub max_variance: u32,
    pub hysteresis: f64,
    pub elevation_range: [f64; 2],
    pub scale_factor: f64,
    pub water_table_size: [u32; 2],
    pub water_solver: WaterSolver,
    pub water_look: WaterLookMode,
    pub water_speed: f64,
    pub water_max_steps: u32,
    pub water_min_time_step: f64,
    pub water_amortize_cfl: bool,
    pub water_edge_walls: bool,
    pub water_attenuation: f64,
    pub evaporation_rate: f64,
    pub snow_line: f64,
    pub snow_melt: f64,
    pub rain_strength: f64,
    pub global_water_add_rate: f64,
    pub global_water_drain_rate: f64,
    pub rain_elevation_range: [f64; 2],
    pub water_opacity: f64,
    pub water_color: [f64; 3],
    pub water_reflection_color: [f64; 3],
    pub rain_radius: f64,
    pub height_color_map: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height_map_plane: Option<[f64; 4]>,
    pub use_contour_lines: bool,
    pub contour_line_spacing: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub world: Option<String>,
    pub color_mode: ColorMode,
    pub box_layout_file: String,
    pub projector_matrix_file: String,
    pub source: String,
    pub smooth_depth: bool,
    pub control_port: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub projector_screen: Option<String>,
    pub pointer_hide_seconds: f64,
    pub key_rain: String,
    pub key_drain: String,
    pub key_rain_at_pointer: String,
    pub key_dry_at_pointer: String,
    pub key_quit: String,
    pub key_previous_color_map: String,
    pub key_next_color_map: String,
    pub key_previous_world: String,
    pub key_next_world: String,
    pub key_editor: String,
    pub key_raise_sand: String,
    pub key_dig_sand: String,
    pub disc_radius: f64,
    pub grid_size: [u32; 2],
    pub remote_enabled: bool,
    pub remote_port: u16,
    pub remote_fps: u32,
    pub show_remote_viewers: bool,
}

impl Default for Settings {
    fn default() -> Settings {
        let mut t = toml::Table::new();
        for d in TABLE {
            if let Some(v) = parse(d, d.default).expect("every default is valid") {
                t.insert(d.name.into(), v);
            }
        }
        from_table(t).expect("TABLE matches the struct")
    }
}

impl Settings {
    fn table(&self) -> toml::Table {
        toml::Table::try_from(self).expect("settings always serialize")
    }

    /// The value in the form `set` takes, `none` for a setting that is not set.
    pub fn get(&self, name: &str) -> Result<String, String> {
        let d = find(name).ok_or_else(|| format!("unknown setting {name}"))?;
        Ok(self.table().get(d.name).map_or("none".into(), show))
    }

    /// The value as the settings file writes it; `None` for a setting that is not set.
    pub fn value(&self, name: &str) -> Option<Value> {
        self.table().get(find(name)?.name).cloned()
    }

    /// Sets one setting by name; an unknown name, a wrong value or one out of range is an error and changes nothing.
    pub fn set(&mut self, name: &str, value: &str) -> Result<(), String> {
        let d = find(name).ok_or_else(|| format!("unknown setting {name}"))?;
        let mut t = self.table();
        match parse(d, value)? {
            Some(v) => t.insert(d.name.into(), v),
            None => t.remove(d.name),
        };
        *self = from_table(t)?;
        Ok(())
    }
}

/// The setting of this name, ignoring case as the control port does.
pub fn find(name: &str) -> Option<&'static Def> {
    TABLE.iter().find(|d| d.name.eq_ignore_ascii_case(name))
}

/// Checks a `set` without applying it: the setting's own name, or the error.
pub fn check(name: &str, value: &str) -> Result<&'static str, String> {
    let d = find(name).ok_or_else(|| format!("unknown setting {name}"))?;
    parse(d, value).map(|_| d.name)
}

/// Reads the settings file. A missing file gives the defaults. An unknown key, a wrong value or one out of range
/// is a warning, in the log and in the list returned, and the default or the clamped value is used.
pub fn load(path: &Path) -> (Settings, Vec<String>) {
    let file = path.display();
    let (settings, warnings) = match std::fs::read_to_string(path) {
        Ok(text) => from_toml(&text, &file.to_string()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => (Settings::default(), vec![]),
        Err(e) => (Settings::default(), vec![format!("{file} cannot be read ({e}); the default settings are used.")]),
    };
    for w in &warnings {
        crate::log::warn(w);
    }
    (settings, warnings)
}

/// The settings file with every setting at its default, each under its help as a comment.
pub fn default_file() -> String {
    let defaults = Settings::default().table();
    let mut out = String::from("# AR Sandbox TC settings. Every setting is optional: one left out takes its default.\n");
    for d in TABLE {
        let mut notes = Vec::new();
        if !d.unit.is_empty() {
            notes.push(d.unit.to_string());
        }
        if d.min.is_finite() && d.min < d.max {
            notes.push(format!("{} to {}", d.min, d.max));
        }
        let notes = if notes.is_empty() { String::new() } else { format!(" ({})", notes.join(", ")) };
        out += &format!("\n# {}{notes}\n", d.help);
        out += &match defaults.get(d.name) {
            Some(v) => format!("{} = {v}\n", d.name),
            None => format!("# {} = (not set)\n", d.name),
        };
    }
    out
}

/// Puts these settings into the settings file, keeping everything else in it: a line that sets one is replaced, the
/// others are added at the end. The old file is kept beside it (`.bak-<date>-<time>`).
pub fn save_values(path: &Path, values: &[(&str, String)]) -> io::Result<()> {
    let old = match std::fs::read_to_string(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        r => r?,
    };
    let line = |name: &str, value: &str| format!("{name} = {}", Value::String(value.into()));
    let sets = |l: &str, name: &str| l.trim_start().strip_prefix(name).is_some_and(|rest| rest.trim_start().starts_with('='));
    let mut lines: Vec<String> = old.lines().map(str::to_string).collect();
    for (name, value) in values {
        match lines.iter_mut().find(|l| sets(l, name)) {
            Some(l) => *l = line(name, value),
            None => lines.push(line(name, value)),
        }
    }
    let text = lines.join("\n") + "\n";
    crate::dump::save_keeping_old(path, text.as_bytes(), "settings file", crate::dump::now())
}

/// Writes the default file, never over an existing one.
pub fn write_default_file(path: &Path) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::OpenOptions::new().write(true).create_new(true).open(path)?.write_all(default_file().as_bytes())
}

fn from_table(t: toml::Table) -> Result<Settings, String> {
    t.try_into().map_err(|e: toml::de::Error| e.to_string())
}

fn from_toml(text: &str, file: &str) -> (Settings, Vec<String>) {
    let given: toml::Table = match toml::from_str(text) {
        Ok(t) => t,
        Err(e) => return (Settings::default(), vec![format!("{file} is not valid TOML, so the default settings are used: {e}")]),
    };
    let mut t = Settings::default().table();
    let mut warnings = Vec::new();
    for (key, v) in given {
        let Some(d) = find(&key) else {
            warnings.push(format!("{file}: there is no setting {key}; it is ignored."));
            continue;
        };
        match raw_from_toml(&v).ok_or_else(|| wrong(d)).and_then(|raw| fit(d, raw, true)) {
            Ok((v, clamped)) => {
                if let Some(range) = clamped {
                    warnings.push(format!("{file}: {range}; {} is used.", show(&v)));
                }
                t.insert(d.name.into(), v);
            }
            Err(e) => warnings.push(format!("{file}: {e}; the default {} is used.", d.default)),
        }
    }
    match from_table(t) {
        Ok(s) => (s, warnings),
        Err(e) => {
            warnings.push(format!("{file}: {e}; the default settings are used."));
            (Settings::default(), warnings)
        }
    }
}

/// A value before it is checked against its setting, from the file or from the text of `set`.
enum Raw {
    Bool(bool),
    Nums(Vec<f64>),
    Text(String),
}

fn raw_from_toml(v: &Value) -> Option<Raw> {
    let num = |v: &Value| match v {
        Value::Integer(i) => Some(*i as f64),
        Value::Float(f) => Some(*f),
        _ => None,
    };
    match v {
        Value::Boolean(b) => Some(Raw::Bool(*b)),
        Value::String(s) => Some(Raw::Text(s.clone())),
        Value::Array(a) => a.iter().map(num).collect::<Option<_>>().map(Raw::Nums),
        v => num(v).map(|x| Raw::Nums(vec![x])),
    }
}

/// Parses `text`, the form `set` takes, into setting `d`'s value; `None` for an optional setting given as `none`.
fn parse(d: &Def, text: &str) -> Result<Option<Value>, String> {
    let text = text.trim();
    if d.default.is_empty() && (text.is_empty() || text.eq_ignore_ascii_case("none")) {
        return Ok(None);
    }
    let raw = match d.kind {
        Bool => match text.to_ascii_lowercase().as_str() {
            "true" | "on" => Raw::Bool(true),
            "false" | "off" => Raw::Bool(false),
            _ => return Err(wrong(d)),
        },
        Text | Choice(_) | Source => Raw::Text(text.to_string()),
        _ => Raw::Nums(text.split_whitespace().map(str::parse).collect::<Result<_, _>>().map_err(|_| wrong(d))?),
    };
    fit(d, raw, false).map(|(v, _)| Some(v))
}

/// Checks a value against its setting. A number out of range is an error, or with `clamp` is clamped and the range
/// returned as a note.
fn fit(d: &Def, raw: Raw, clamp: bool) -> Result<(Value, Option<String>), String> {
    match (d.kind, raw) {
        (Bool, Raw::Bool(b)) => Ok((Value::Boolean(b), None)),
        (Text, Raw::Text(s)) if !s.is_empty() => Ok((Value::String(s), None)),
        (Choice(words), Raw::Text(s))
            if words.iter().any(|w| if w.ends_with(':') { s.len() > w.len() && s.starts_with(w) } else { s == *w }) =>
        {
            Ok((Value::String(s), None))
        }
        (Source, Raw::Text(s)) if crate::depth::KINDS.iter().any(|k| k.0.eq_ignore_ascii_case(s.split(':').next().unwrap_or(""))) => {
            Ok((Value::String(s), None))
        }
        (Int | Float | Interval | Size | Plane | Color, Raw::Nums(mut n)) => {
            let count = match d.kind {
                Interval | Size => 2,
                Color => 3,
                Plane => 4,
                _ => 1,
            };
            let whole = matches!(d.kind, Int | Size);
            if n.len() != count || n.iter().any(|x| !x.is_finite() || (whole && x.fract() != 0.0)) {
                return Err(wrong(d));
            }
            let mut clamped = None;
            if n.iter().any(|x| *x < d.min || *x > d.max) {
                let range = format!("{} must be between {} and {}", d.name, d.min, d.max);
                if !clamp {
                    return Err(range);
                }
                n.iter_mut().for_each(|x| *x = x.clamp(d.min, d.max));
                clamped = Some(range);
            }
            if d.kind == Interval && n[0] >= n[1] {
                return Err(format!("{} needs the low value first", d.name));
            }
            if d.kind == Plane && n[..3] == [0.0; 3] {
                return Err(format!("{} needs a normal: its first three numbers cannot all be 0", d.name));
            }
            let v = |x: f64| if whole { Value::Integer(x as i64) } else { Value::Float(x) };
            let value = if count == 1 { v(n[0]) } else { Value::Array(n.into_iter().map(v).collect()) };
            Ok((value, clamped))
        }
        _ => Err(wrong(d)),
    }
}

fn wrong(d: &Def) -> String {
    let takes = match d.kind {
        Bool => "on or off".to_string(),
        Int => "a whole number".into(),
        Float => "a number".into(),
        Interval => "two numbers, low then high".into(),
        Size => "two whole numbers".into(),
        Plane => "four numbers".into(),
        Color => "three numbers from 0 to 1: red, green, blue".into(),
        Text => "a name".into(),
        Source => format!("a depth source: {}", crate::depth::KINDS.iter().map(|k| k.1).collect::<Vec<_>>().join("; ")),
        Choice(words) => {
            let words: Vec<String> = words.iter().map(|w| if w.ends_with(':') { format!("{w}<...>") } else { w.to_string() }).collect();
            format!("one of {}", words.join(", "))
        }
    };
    format!("{} takes {takes}", d.name)
}

/// A value in the form `set` takes: text without quotes, numbers separated by spaces.
pub fn show(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().map(show).collect::<Vec<_>>().join(" "),
        v => v.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_values_replaces_its_lines_and_keeps_the_rest() {
        let dir = std::env::temp_dir().join(format!("tc-save-values-{}", std::process::id()));
        let path = dir.join("sandbox.toml");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, "# my sandbox\nwaterSpeed = 2\n  keyEditor = \"F2\"\n# keyNextWorld = \"End\"\n").unwrap();
        save_values(&path, &[("keyEditor", "E, MouseMiddle".into()), ("keyNextWorld", "Pad button 3".into())]).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text, "# my sandbox\nwaterSpeed = 2\nkeyEditor = \"E, MouseMiddle\"\n# keyNextWorld = \"End\"\nkeyNextWorld = \"Pad button 3\"\n");
        let (s, warnings) = from_toml(&text, "sandbox.toml");
        assert!(warnings.is_empty() && s.key_next_world == "Pad button 3" && s.water_speed == 2.0, "{warnings:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn table_and_struct_agree() {
        let defaults = Settings::default();
        assert_eq!(defaults.table().len(), TABLE.iter().filter(|d| !d.default.is_empty()).count());
        for (i, a) in TABLE.iter().enumerate() {
            assert!(TABLE[..i].iter().all(|b| !b.name.eq_ignore_ascii_case(a.name)), "{} twice", a.name);
        }
        assert!(defaults.water_edge_walls, "etc/SARndbox.cfg turns the walls on, against the code's default");
        assert_eq!(
            (defaults.water_table_size, defaults.water_solver, defaults.water_look, defaults.color_mode, defaults.height_map_plane),
            ([320, 240], WaterSolver::Auto, WaterLookMode::Realistic, ColorMode::Auto, None)
        );
    }

    #[test]
    fn default_file_loads_back_as_the_defaults() {
        let text = default_file();
        for line in ["waterSpeed = 1.0\n", "waterTableSize = [320, 240]\n", "waterSolver = \"auto\"\n", "waterLook = \"realistic\"\n", "# heightMapPlane = (not set)\n", "source = \"kinect\"\n"] {
            assert!(text.contains(line), "{line}");
        }
        assert!(text.contains("# Height between contour lines. (cm, 0.1 to 100)\n"));
        assert_eq!(from_toml(&text, "default"), (Settings::default(), vec![]));
    }

    // Scope 06, check 5.
    #[test]
    fn file_with_every_setting_one_out_of_range_and_one_unknown() {
        let text = r#"
            numAveragingSlots = 20
            minNumSamples = 8
            maxVariance = 3
            hysteresis = 0.2
            elevationRange = [-10.0, 25.0]
            scaleFactor = 100
            waterTableSize = [640, 480]
            waterSolver = "eco"
            waterLook = "classic"
            waterSpeed = 50.0
            waterMaxSteps = 40
            waterMinTimeStep = 0.001
            waterAmortizeCfl = false
            waterEdgeWalls = false
            waterAttenuation = 0.01
            evaporationRate = -0.01
            snowLine = 20.0
            snowMelt = 0.1
            rainStrength = 0.5
            globalWaterAddRate = 0.5
            globalWaterDrainRate = 1.5
            rainElevationRange = [-5, 15]
            waterOpacity = 1.5
            waterColor = [0.1, 0.2, 0.9]
            waterReflectionColor = [1, 0.5, 0]
            rainRadius = 8.0
            heightColorMap = "VanillaTopo.cpt"
            heightMapPlane = [0.0, 0.0, 1.0, -120.0]
            useContourLines = false
            contourLineSpacing = 1.5
            world = "coral-lagoon"
            colorMode = "plain"
            boxLayoutFile = "/srv/sandbox/BoxLayout.txt"
            projectorMatrixFile = 'C:\Sandbox\ProjectorMatrix.dat'
            source = "synthetic:islands"
            smoothDepth = false
            controlPort = 9000
            projectorScreen = "HDMI-1"
            pointerHideSeconds = 3
            keyRain = "Q"
            keyDrain = "W"
            keyRainAtPointer = "E"
            keyDryAtPointer = "D"
            keyQuit = "F10"
            keyPreviousColorMap = "PageUp"
            keyNextColorMap = "PageDown"
            keyPreviousWorld = "Home"
            keyNextWorld = "End"
            keyEditor = "F2"
            keyRaiseSand = "MouseBack, Pad button 1"
            keyDigSand = "Pad button 2"
            discRadius = 7.5
            gridSize = [5, 4]
            remoteEnabled = true
            remotePort = 26010
            remoteFps = 15
            showRemoteViewers = true
            waterColour = [0.1, 0.2, 0.9]
        "#;
        for d in TABLE {
            assert!(text.contains(&format!(" {} = ", d.name)), "the test file lacks {}", d.name);
        }
        let (s, warnings) = from_toml(text, "sandbox.toml");
        let expected = Settings {
            num_averaging_slots: 20,
            min_num_samples: 8,
            max_variance: 3,
            hysteresis: 0.2,
            elevation_range: [-10.0, 25.0],
            scale_factor: 100.0,
            water_table_size: [640, 480],
            water_solver: WaterSolver::Eco,
            water_look: WaterLookMode::Classic,
            water_speed: 10.0,
            water_max_steps: 40,
            water_min_time_step: 0.001,
            water_amortize_cfl: false,
            water_edge_walls: false,
            water_attenuation: 0.01,
            evaporation_rate: -0.01,
            snow_line: 20.0,
            snow_melt: 0.1,
            rain_strength: 0.5,
            global_water_add_rate: 0.5,
            global_water_drain_rate: 1.5,
            rain_elevation_range: [-5.0, 15.0],
            water_opacity: 1.5,
            water_color: [0.1, 0.2, 0.9],
            water_reflection_color: [1.0, 0.5, 0.0],
            rain_radius: 8.0,
            height_color_map: "VanillaTopo.cpt".into(),
            height_map_plane: Some([0.0, 0.0, 1.0, -120.0]),
            use_contour_lines: false,
            contour_line_spacing: 1.5,
            world: Some("coral-lagoon".into()),
            color_mode: ColorMode::Plain,
            box_layout_file: "/srv/sandbox/BoxLayout.txt".into(),
            projector_matrix_file: r"C:\Sandbox\ProjectorMatrix.dat".into(),
            source: "synthetic:islands".into(),
            smooth_depth: false,
            control_port: 9000,
            projector_screen: Some("HDMI-1".into()),
            pointer_hide_seconds: 3.0,
            key_rain: "Q".into(),
            key_drain: "W".into(),
            key_rain_at_pointer: "E".into(),
            key_dry_at_pointer: "D".into(),
            key_quit: "F10".into(),
            key_previous_color_map: "PageUp".into(),
            key_next_color_map: "PageDown".into(),
            key_previous_world: "Home".into(),
            key_next_world: "End".into(),
            key_editor: "F2".into(),
            key_raise_sand: "MouseBack, Pad button 1".into(),
            key_dig_sand: "Pad button 2".into(),
            disc_radius: 7.5,
            grid_size: [5, 4],
            remote_enabled: true,
            remote_port: 26010,
            remote_fps: 15,
            show_remote_viewers: true,
        };
        assert_eq!(s, expected);
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings.contains(&"sandbox.toml: waterSpeed must be between 0 and 10; 10.0 is used.".to_string()), "{warnings:?}");
        assert!(warnings.contains(&"sandbox.toml: there is no setting waterColour; it is ignored.".to_string()), "{warnings:?}");
    }

    #[test]
    fn wrong_values_in_the_file_fall_back_to_the_default() {
        let text = "waterEdgeWalls = \"yes\"\ncolorMode = \"vivid\"\nelevationRange = [25, -10]\nwaterMaxSteps = 2.5\nsource = \"lidar\"";
        let (s, warnings) = from_toml(text, "f");
        assert_eq!(s, Settings::default());
        assert_eq!(warnings.len(), 5, "{warnings:?}");
        assert!(warnings.contains(&"f: colorMode takes one of auto, srgb, plain; the default auto is used.".to_string()), "{warnings:?}");
        let (s, warnings) = from_toml("waterSpeed = ", "f");
        assert_eq!(s, Settings::default());
        assert!(warnings[0].starts_with("f is not valid TOML"), "{warnings:?}");
    }

    #[test]
    fn get_and_set_by_name() {
        let mut s = Settings::default();
        assert_eq!(s.get("waterSpeed").as_deref(), Ok("1.0"));
        s.set("WATERSPEED", "2.5").unwrap();
        assert_eq!((s.water_speed, s.get("waterSpeed").unwrap()), (2.5, "2.5".to_string()));
        assert_eq!(s.set("waterSpeed", "50"), Err("waterSpeed must be between 0 and 10".into()));
        assert_eq!(s.set("waterSpeed", "fast"), Err("waterSpeed takes a number".into()));
        assert_eq!(s.set("waterSpeed", "NaN"), Err("waterSpeed takes a number".into()));
        assert_eq!(s.set("waterSped", "1"), Err("unknown setting waterSped".into()));
        assert_eq!(s.water_speed, 2.5);
        s.set("useContourLines", "off").unwrap();
        s.set("elevationRange", "-10 25").unwrap();
        s.set("heightMapPlane", "0 0 1 -120").unwrap();
        s.set("source", "file:/data/rec 1").unwrap();
        s.set("colorMode", "srgb").unwrap();
        s.set("projectorScreen", "DP-2").unwrap();
        assert_eq!(s.get("heightMapPlane").unwrap(), "0.0 0.0 1.0 -120.0");
        assert_eq!(s.get("elevationRange").unwrap(), "-10.0 25.0");
        assert_eq!(s.get("waterTableSize").unwrap(), "320 240");
        assert_eq!(s.get("waterSolver").unwrap(), "auto");
        assert_eq!(s.get("waterLook").unwrap(), "realistic");
        s.set("waterSolver", "compute").unwrap();
        s.set("waterLook", "classic").unwrap();
        assert_eq!((s.water_solver, s.water_look), (WaterSolver::Compute, WaterLookMode::Classic));
        assert_eq!((s.use_contour_lines, s.source.as_str(), s.color_mode), (false, "file:/data/rec 1", ColorMode::Srgb));
        assert_eq!(s.set("elevationRange", "25 -10"), Err("elevationRange needs the low value first".into()));
        assert_eq!(s.set("heightMapPlane", "0 0 0 5"), Err("heightMapPlane needs a normal: its first three numbers cannot all be 0".into()));
        assert_eq!(s.set("waterMaxSteps", "2.5"), Err("waterMaxSteps takes a whole number".into()));
        assert!(s.set("source", "lidar:x").unwrap_err().contains("synthetic:<scene>"));
        s.set("heightMapPlane", "none").unwrap();
        s.set("projectorScreen", "none").unwrap();
        assert_eq!((s.get("heightMapPlane").unwrap(), s.projector_screen), ("none".to_string(), None));
        assert_eq!(check("contourlinespacing", "0"), Err("contourLineSpacing must be between 0.1 and 100".into()));
        assert_eq!(check("contourlinespacing", "1"), Ok("contourLineSpacing"));
    }

    #[test]
    fn missing_file_gives_defaults_and_the_default_file_is_never_overwritten() {
        let dir = std::env::temp_dir().join(format!("tc-settings-{}", std::process::id()));
        let path = dir.join("sandbox.toml");
        assert_eq!(load(&path), (Settings::default(), vec![]));
        write_default_file(&path).unwrap();
        assert_eq!(load(&path), (Settings::default(), vec![]));
        assert_eq!(write_default_file(&path).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
