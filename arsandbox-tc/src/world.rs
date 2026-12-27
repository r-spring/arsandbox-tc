// AR Sandbox TC: worlds. A world is a named look for the sandbox: sand colours, contour lines, water colour and
// behaviour, and animation layers, kept in a TOML file. It replaces the fork's world scripts (bin/*.sh), which sent
// the same settings down the control pipe.
// Copyright (C) 2026 the AR Sandbox TC authors.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.
//
// A world file looks like the settings file, with a label and layers:
//
//     label = "Coral Lagoon"
//     heightColorMap = "CoralLagoon.cpt"
//     waterColor = [0.0, 0.27, 0.82]
//
//     [[layer]]
//     animation = "MercuryFlow"
//     blend = "screen"
//     opacity = 0.85

use crate::layers::{Layer, MAX_LAYERS};
use crate::settings::{self, Settings};
use std::path::{Path, PathBuf};
use toml::Value;

/// The settings a world can set. Showing a world first puts all of them back to the sandbox's own settings, so a
/// world changes exactly what its file names. Values are in the control port's units (cm).
pub const LOOK: &[&str] = &[
    "heightColorMap",
    "useContourLines",
    "contourLineSpacing",
    "waterColor",
    "waterReflectionColor",
    "waterOpacity",
    "waterLook",
    "waterSpeed",
    "waterAttenuation",
    "evaporationRate",
    "rainStrength",
];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct World {
    /// The name people see; the file name when empty.
    pub label: String,
    /// Look settings by their names in `LOOK`, as the settings file writes them.
    pub settings: Vec<(&'static str, Value)>,
    pub layers: Vec<Layer>,
}

/// The values the editor's controls give, so a hand-written world does not fail without a word in front of visitors.
fn check_layers(layers: &[Layer]) -> Result<(), String> {
    if layers.len() > MAX_LAYERS {
        return Err(format!("a world has at most {MAX_LAYERS} layers"));
    }
    for l in layers {
        let a = &l.animation;
        if !(0.0..=1.0).contains(&l.opacity) {
            return Err(format!("the layer {a} needs an opacity from 0 to 1"));
        }
        if !(l.speed >= 0.0 && l.speed.is_finite()) {
            return Err(format!("the layer {a} needs a speed of 0 or more"));
        }
        if l.heights.is_some_and(|[lo, hi]| !(lo <= hi && lo.is_finite() && hi.is_finite())) {
            return Err(format!("the layer {a} needs its heights low first, then high"));
        }
    }
    Ok(())
}

impl World {
    pub fn parse(text: &str) -> Result<World, String> {
        let table: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
        let mut w = World::default();
        for (key, v) in table {
            match key.as_str() {
                "label" => w.label = v.as_str().ok_or("label takes text in quotes")?.to_string(),
                "layer" => {
                    w.layers = v.try_into().map_err(|e: toml::de::Error| format!("a layer is not understood: {e}"))?;
                    check_layers(&w.layers)?;
                }
                _ => {
                    let Some(name) = LOOK.iter().find(|n| n.eq_ignore_ascii_case(&key)) else {
                        return Err(format!("a world cannot set {key}; it can set {}", LOOK.join(", ")));
                    };
                    settings::check(name, &settings::show(&v))?;
                    w.settings.push((name, v));
                }
            }
        }
        Ok(w)
    }

    pub fn load(path: &Path) -> Result<World, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("Cannot read the world {}: {e}", path.display()))?;
        Self::parse(&text).map_err(|e| format!("The world {} cannot be used: {e}.", path.display()))
    }

    /// The world as it is on screen now: every look setting's value and the layers.
    pub fn of(label: &str, s: &Settings, layers: &[Layer]) -> World {
        let settings = LOOK.iter().filter_map(|n| Some((*n, s.value(n)?))).collect();
        World { label: label.into(), settings, layers: layers.to_vec() }
    }

    pub fn to_toml(&self) -> String {
        let mut t = toml::Table::new();
        if !self.label.is_empty() {
            t.insert("label".into(), Value::String(self.label.clone()));
        }
        for (n, v) in &self.settings {
            t.insert(n.to_string(), v.clone());
        }
        let mut text = toml::to_string(&t).expect("a table always serializes");
        if !self.layers.is_empty() {
            #[derive(serde::Serialize)]
            struct Layers<'a> {
                layer: &'a [Layer],
            }
            text += "\n";
            text += &toml::to_string(&Layers { layer: &self.layers }).expect("layers always serialize");
        }
        text
    }

    /// The value to set for each look setting: the world's own, else the sandbox's own setting (`start`).
    pub fn look_values(&self, start: &Settings) -> Vec<(&'static str, String)> {
        LOOK.iter()
            .filter_map(|n| {
                let v = self.settings.iter().find(|(m, _)| m == n).map(|(_, v)| v.clone()).or_else(|| start.value(n))?;
                Some((*n, settings::show(&v)))
            })
            .collect()
    }
}

/// The files with the extension in the folders, by name (the file name without it), each name once: an earlier
/// folder's file wins. Sorted by name, ignoring case.
pub fn named_files(dirs: &[PathBuf], ext: &str) -> Vec<(String, PathBuf)> {
    let mut seen = std::collections::HashSet::new();
    let mut found: Vec<(String, String, PathBuf)> = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        for p in entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case(ext))) {
            let name = p.file_stem().unwrap_or_default().to_string_lossy().to_string();
            let key = name.to_lowercase();
            if seen.insert(key.clone()) {
                found.push((key, name, p));
            }
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found.into_iter().map(|(_, name, p)| (name, p)).collect()
}

/// A file name for a world or colour map from what a person typed: letters, digits, spaces, `-` and `_` kept. Not
/// Windows' device names, which name no file there.
pub fn file_name(typed: &str) -> Option<String> {
    let name: String = typed.trim().chars().filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_')).collect();
    let name = name.trim().to_string();
    let up = name.to_ascii_uppercase();
    let device = matches!(up.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (up.len() == 4 && (up.starts_with("COM") || up.starts_with("LPT")) && up.as_bytes()[3].is_ascii_digit());
    (!name.is_empty() && !device).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layers::Blend;

    const CORAL: &str = r#"
        label = "Coral Lagoon"
        heightColorMap = "CoralLagoon.cpt"
        useContourLines = true
        contourLineSpacing = 4.0
        waterColor = [0.0, 0.27, 0.82]

        [[layer]]
        animation = "MercuryFlow"
        blend = "screen"
        opacity = 0.85

        [[layer]]
        animation = "OrbitTrap"
        heights = [-5.0, 10.0]
        speed = 0.5
        on = false
    "#;

    #[test]
    fn a_world_reads_and_writes_back() {
        let w = World::parse(CORAL).unwrap();
        assert_eq!(w.label, "Coral Lagoon");
        assert_eq!(w.settings.len(), 4);
        assert_eq!(w.layers.len(), 2);
        assert_eq!(w.layers[0].blend, Blend::Screen);
        assert_eq!((w.layers[0].speed, w.layers[0].on, w.layers[0].heights), (1.0, true, None));
        assert_eq!((w.layers[1].speed, w.layers[1].on, w.layers[1].heights), (0.5, false, Some([-5.0, 10.0])));
        assert_eq!(World::parse(&w.to_toml()).unwrap(), w, "{}", w.to_toml());
    }

    #[test]
    fn a_world_sets_its_own_values_and_the_sandbox_s_for_the_rest() {
        let w = World::parse(CORAL).unwrap();
        let start = Settings::default();
        let values = w.look_values(&start);
        assert_eq!(values.len(), LOOK.len());
        let get = |n: &str| values.iter().find(|(m, _)| *m == n).unwrap().1.clone();
        assert_eq!(get("heightColorMap"), "CoralLagoon.cpt");
        assert_eq!(get("waterColor"), "0.0 0.27 0.82");
        assert_eq!(get("waterSpeed"), start.get("waterSpeed").unwrap());
        let mut s = start.clone();
        for (n, v) in &values {
            s.set(n, v).unwrap();
        }
        assert_eq!(World::of("x", &s, &[]).look_values(&start), values);
    }

    #[test]
    fn wrong_worlds_are_refused() {
        for (text, error) in [
            ("source = \"kinect\"", "a world cannot set source"),
            ("waterColor = [2, 0, 0]", "waterColor must be between 0 and 1"),
            ("[[layer]]\nopacity = 1", "a layer is not understood"),
            ("[[layer]]\nanimation = \"x\"\nblend = \"glow\"", "a layer is not understood"),
            ("label = 3", "label takes text in quotes"),
            ("[[layer]]\nanimation = \"x\"\nheights = [10.0, -5.0]", "the layer x needs its heights low first"),
            ("[[layer]]\nanimation = \"x\"\nspeed = nan", "the layer x needs a speed of 0 or more"),
            ("[[layer]]\nanimation = \"x\"\nopacity = 1.5", "the layer x needs an opacity from 0 to 1"),
            (&"[[layer]]\nanimation = \"x\"\n".repeat(MAX_LAYERS + 1), "a world has at most 8 layers"),
        ] {
            let e = World::parse(text).unwrap_err();
            assert!(e.starts_with(error), "{text}: {e}");
        }
    }

    #[test]
    fn shipped_worlds_load_with_their_colour_maps_and_animations() {
        let share = Path::new(env!("CARGO_MANIFEST_DIR")).join("share");
        let worlds = named_files(&[share.join("etc/worlds")], "toml");
        assert!(worlds.len() >= 14, "{worlds:?}");
        for (name, path) in worlds {
            let w = World::load(&path).unwrap();
            assert!(!w.label.is_empty(), "{name} has no label");
            for (n, v) in &w.settings {
                if *n == "heightColorMap" {
                    assert!(share.join("etc").join(v.as_str().unwrap()).is_file(), "{name}: no colour map {v}");
                }
            }
            for l in &w.layers {
                assert!(share.join("shaders/animations").join(format!("{}.fs", l.animation)).is_file(), "{name}: no animation {}", l.animation);
            }
        }
    }

    #[test]
    fn names_from_typing() {
        assert_eq!(file_name("  My world/../x "), Some("My worldx".into()));
        assert_eq!(file_name("../"), None);
        assert_eq!((file_name("nul"), file_name("Com1"), file_name("Console")), (None, None, Some("Console".into())));
        assert_eq!(file_name("Lava_2"), Some("Lava_2".into()));
    }
}
