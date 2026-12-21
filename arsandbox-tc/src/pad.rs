// AR Sandbox TC: controllers and arcade buttons, read through the system's plain joystick interface (Linux
// /dev/input/js*, Windows winmm), which every USB game controller and arcade button encoder offers. Their presses
// are named as the controls settings write them: "Pad button 3" (counted from 1), "Pad left", "Pad up", "Pad axis 4+".
// Copyright (C) 2026 the AR Sandbox TC authors.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

/// A stick or pad axis this far from its middle, out of 1, counts as pressed that way.
const PRESSED: f64 = 0.5;
/// A held axis lets go once it comes back closer than this, so noise near `PRESSED` does not chatter.
const RELEASED: f64 = 0.35;

fn button(n: u32) -> String {
    format!("Pad button {}", n + 1)
}

/// The name of an axis held one way (`way` -1 or 1): the first two are the stick's left/right and up/down.
fn axis(n: u32, way: i8) -> String {
    match (n, way) {
        (0, -1) => "Pad left".into(),
        (0, _) => "Pad right".into(),
        (1, -1) => "Pad up".into(),
        (1, _) => "Pad down".into(),
        (n, -1) => format!("Pad axis {}-", n + 1),
        (n, _) => format!("Pad axis {}+", n + 1),
    }
}

/// Which way an axis reads (-1, 0, or 1), with hysteresis from its previous `held` state.
fn axis_state(held: i8, value: f64) -> i8 {
    if value <= -PRESSED {
        -1
    } else if value >= PRESSED {
        1
    } else if held == -1 && value <= -RELEASED {
        -1
    } else if held == 1 && value >= RELEASED {
        1
    } else {
        0
    }
}

/// An axis moved to `value` (-1 to 1) from the way it was held: up to two events (release, then press), with no
/// heap allocation when nothing changes.
fn axis_moved(n: u32, held: &mut i8, value: f64) -> [Option<(String, bool)>; 2] {
    let way = axis_state(*held, value);
    let mut out = [None, None];
    if way != *held {
        let mut i = 0;
        if *held != 0 {
            out[i] = Some((axis(n, *held), false));
            i += 1;
        }
        if way != 0 {
            out[i] = Some((axis(n, way), true));
        }
        *held = way;
    }
    out
}

#[cfg(any(windows, test))]
fn normalize_axis(v: u32, min: u32, max: u32) -> f64 {
    let (lo, hi) = if max > min { (f64::from(min), f64::from(max)) } else { (0.0, 65535.0) };
    ((f64::from(v) - lo) / (hi - lo) * 2.0 - 1.0).clamp(-1.0, 1.0)
}

#[cfg(any(windows, test))]
fn hat_dir(pov: u32) -> Option<u32> {
    (pov <= 36000).then_some((pov + 4500) / 9000 % 4)
}

#[cfg(target_os = "linux")]
mod sys {
    use std::collections::{HashMap, HashSet};
    use std::io::Read;
    use std::path::{Path, PathBuf};
    use std::sync::mpsc::{channel, Receiver, Sender};
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::Duration;

    pub struct Pads {
        rx: Receiver<(String, bool)>,
        stop: Arc<(Mutex<bool>, Condvar)>,
    }

    fn is_js_name(name: &std::ffi::OsStr) -> bool {
        name.to_str()
            .and_then(|n| n.strip_prefix("js"))
            .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
    }

    impl Pads {
        /// Looks for joysticks every two seconds and reads each one found on a thread of its own, until it goes.
        pub fn start() -> Pads {
            let (tx, rx) = channel();
            let open: Arc<Mutex<HashSet<PathBuf>>> = Arc::default();
            let stop: Arc<(Mutex<bool>, Condvar)> = Arc::default();
            let scanner_stop = stop.clone();
            let _ = std::thread::Builder::new().name("pads".into()).spawn(move || {
                let (lock, cvar) = &*scanner_stop;
                loop {
                    let input_dir = Path::new("/dev/input");
                    if let Ok(entries) = std::fs::read_dir(input_dir) {
                        for entry in entries.flatten() {
                            // Check the entry name before allocating a PathBuf for unrelated /dev/input files.
                            let file_name = entry.file_name();
                            if !is_js_name(&file_name) {
                                continue;
                            }
                            let path = entry.path();
                            if open.lock().expect("not poisoned").contains(&path) {
                                continue;
                            }
                            // One this user may not read (keyd's virtual pointer, say) is no controller of theirs: skipped.
                            let Ok(file) = std::fs::File::open(&path) else { continue };
                            crate::log::info(&format!("Controller {}", path.display()));
                            open.lock().expect("not poisoned").insert(path.clone());
                            let (tx, open) = (tx.clone(), open.clone());
                            let _ = std::thread::Builder::new().name("pad".into()).spawn(move || {
                                read(file, &tx);
                                open.lock().expect("not poisoned").remove(&path);
                            });
                        }
                    }
                    let stopped = lock.lock().expect("not poisoned");
                    let (stopped, _) = cvar.wait_timeout_while(stopped, Duration::from_secs(2), |s| !*s).expect("not poisoned");
                    if *stopped {
                        return;
                    }
                }
            });
            Pads { rx, stop }
        }

        pub fn events(&mut self) -> Vec<(String, bool)> {
            self.rx.try_iter().collect()
        }
    }

    impl Drop for Pads {
        fn drop(&mut self) {
            let (lock, cvar) = &*self.stop;
            *lock.lock().expect("not poisoned") = true;
            cvar.notify_all();
        }
    }

    /// Linux's `struct js_event`, 8 bytes, until the controller goes or nobody listens.
    fn read(mut file: std::fs::File, tx: &Sender<(String, bool)>) {
        let mut held: HashMap<u32, i8> = HashMap::new();
        let mut e = [0u8; 8];
        while file.read_exact(&mut e).is_ok() {
            let (value, kind, number) = (i16::from_le_bytes([e[4], e[5]]), e[6], u32::from(e[7]));
            match kind {
                0x01 => {
                    if tx.send((super::button(number), value != 0)).is_err() {
                        return;
                    }
                }
                0x02 => {
                    let slot = held.entry(number).or_default();
                    for ev in super::axis_moved(number, slot, f64::from(value) / 32767.0).into_iter().flatten() {
                        if tx.send(ev).is_err() {
                            return;
                        }
                    }
                }
                // 0x80 marks the state sent on opening: seed axes without emitting, so resting triggers at -1.0 stay quiet.
                0x82 => {
                    held.insert(number, super::axis_state(0, f64::from(value) / 32767.0));
                }
                _ => {}
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use std::ffi::OsStr;

        #[test]
        fn js_name_matches_numbered_devices_only() {
            assert!(super::is_js_name(OsStr::new("js0")));
            assert!(super::is_js_name(OsStr::new("js12")));
            assert!(!super::is_js_name(OsStr::new("js")));
            assert!(!super::is_js_name(OsStr::new("jsfoo")));
            assert!(!super::is_js_name(OsStr::new("event3")));
        }

        #[test]
        fn reads_presses_and_skips_the_opening_state() {
            // struct js_event: time (u32), value (i16), type (u8), number (u8).
            let ev = |value: i16, kind: u8, number: u8| [&0u32.to_le_bytes()[..], &value.to_le_bytes(), &[kind, number]].concat();
            let path = std::env::temp_dir().join(format!("tc-js-{}", std::process::id()));
            // Include an opening axis resting at -1.0 (0x82): nudging it slightly must not fire a press.
            let bytes = [
                ev(1, 0x81, 0),
                ev(-32767, 0x82, 2),
                ev(-32000, 0x02, 2),
                ev(1, 0x01, 2),
                ev(0, 0x01, 2),
                ev(-32767, 0x02, 1),
                ev(0, 0x02, 1),
            ]
            .concat();
            std::fs::write(&path, bytes).unwrap();
            let (tx, rx) = std::sync::mpsc::channel();
            super::read(std::fs::File::open(&path).unwrap(), &tx);
            std::fs::remove_file(&path).unwrap();
            let got: Vec<(String, bool)> = rx.try_iter().collect();
            let want = [("Pad button 3", true), ("Pad button 3", false), ("Pad up", true), ("Pad up", false)];
            assert_eq!(got, want.map(|(n, p)| (n.to_string(), p)));
        }
    }
}

#[cfg(windows)]
mod sys {
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Media::Multimedia::{
        joyGetDevCapsW, joyGetPosEx, JOYCAPSW, JOYCAPS_HASPOV, JOYCAPS_HASR, JOYCAPS_HASU, JOYCAPS_HASV, JOYCAPS_HASZ,
        JOYERR_NOERROR, JOYINFOEX, JOY_RETURNBUTTONS, JOY_RETURNPOV, JOY_RETURNR, JOY_RETURNU, JOY_RETURNV, JOY_RETURNX,
        JOY_RETURNY, JOY_RETURNZ,
    };

    const MAX_PADS: usize = 16;
    const NUM_AXES: usize = 6;
    const HAT_NAMES: [&str; 4] = ["Pad hat up", "Pad hat right", "Pad hat down", "Pad hat left"];

    #[derive(Clone, Copy)]
    struct Caps {
        flags: u32,
        axis_present: [bool; NUM_AXES],
        axis_range: [(u32, u32); NUM_AXES],
        has_pov: bool,
    }

    impl Default for Caps {
        fn default() -> Self {
            Caps {
                flags: (JOY_RETURNX | JOY_RETURNY | JOY_RETURNPOV | JOY_RETURNBUTTONS) as u32,
                axis_present: [true, true, false, false, false, false],
                axis_range: [(0, 65535); NUM_AXES],
                has_pov: true,
            }
        }
    }

    fn query_caps(id: u32) -> Caps {
        let mut c = JOYCAPSW::default();
        if unsafe { joyGetDevCapsW(id as usize, &mut c, std::mem::size_of::<JOYCAPSW>() as u32) } != JOYERR_NOERROR {
            return Caps::default();
        }
        // Copy fields out of packed(1) JOYCAPSW by value; never borrow them.
        let w_caps = c.wCaps;
        let has_z = w_caps & JOYCAPS_HASZ != 0;
        let has_r = w_caps & JOYCAPS_HASR != 0;
        let has_u = w_caps & JOYCAPS_HASU != 0;
        let has_v = w_caps & JOYCAPS_HASV != 0;
        let has_pov = w_caps & JOYCAPS_HASPOV != 0;
        let mut flags = (JOY_RETURNBUTTONS | JOY_RETURNX | JOY_RETURNY) as u32;
        if has_z {
            flags |= JOY_RETURNZ as u32;
        }
        if has_r {
            flags |= JOY_RETURNR as u32;
        }
        if has_u {
            flags |= JOY_RETURNU as u32;
        }
        if has_v {
            flags |= JOY_RETURNV as u32;
        }
        if has_pov {
            flags |= JOY_RETURNPOV as u32;
        }
        Caps {
            flags,
            axis_present: [true, true, has_z, has_r, has_u, has_v],
            axis_range: [
                (c.wXmin, c.wXmax),
                (c.wYmin, c.wYmax),
                (c.wZmin, c.wZmax),
                (c.wRmin, c.wRmax),
                (c.wUmin, c.wUmax),
                (c.wVmin, c.wVmax),
            ],
            has_pov,
        }
    }

    /// Each joystick's buttons, axes, hat and reported ranges as last read.
    #[derive(Clone, Copy)]
    struct State {
        caps: Caps,
        buttons: u32,
        axes: [i8; NUM_AXES],
        hat: Option<u32>,
    }

    pub struct Pads {
        /// By joystick number; `None` when nothing is plugged in there.
        pads: [Option<State>; MAX_PADS],
        last_look: Option<Instant>,
    }

    fn read(id: u32, flags: u32) -> Option<JOYINFOEX> {
        let mut j = JOYINFOEX { dwSize: std::mem::size_of::<JOYINFOEX>() as u32, dwFlags: flags, ..Default::default() };
        (unsafe { joyGetPosEx(id, &mut j) } == JOYERR_NOERROR).then_some(j)
    }

    fn axis_values(j: &JOYINFOEX) -> [u32; NUM_AXES] {
        // Copy fields out of packed(1) JOYINFOEX by value; never borrow them.
        [j.dwXpos, j.dwYpos, j.dwZpos, j.dwRpos, j.dwUpos, j.dwVpos]
    }

    impl Pads {
        pub fn start() -> Pads {
            Pads { pads: [None; MAX_PADS], last_look: None }
        }

        /// Reads the joysticks plugged in; every two seconds also looks for new ones, as asking an empty number is slow.
        pub fn events(&mut self) -> Vec<(String, bool)> {
            let look = self.last_look.is_none_or(|t| t.elapsed() >= Duration::from_secs(2));
            if look {
                self.last_look = Some(Instant::now());
            }
            let mut out = Vec::new();
            for (id, pad) in self.pads.iter_mut().enumerate() {
                let flags = match pad {
                    Some(s) => s.caps.flags,
                    None if look => (JOY_RETURNX | JOY_RETURNY | JOY_RETURNPOV | JOY_RETURNBUTTONS) as u32,
                    None => continue,
                };
                let Some(j) = read(id as u32, flags) else {
                    *pad = None;
                    continue;
                };
                if pad.is_none() {
                    let caps = query_caps(id as u32);
                    // Re-read with the device's full axis/POV flags so initial state covers every reported control.
                    let init = read(id as u32, caps.flags).unwrap_or(j);
                    let vals = axis_values(&init);
                    let mut axes = [0i8; NUM_AXES];
                    for n in 0..NUM_AXES {
                        if caps.axis_present[n] {
                            let (lo, hi) = caps.axis_range[n];
                            axes[n] = super::axis_state(0, super::normalize_axis(vals[n], lo, hi));
                        }
                    }
                    let hat = caps.has_pov.then(|| super::hat_dir(init.dwPOV)).flatten();
                    crate::log::info(&format!("Controller {}", id + 1));
                    // Plugged in holding a button, stick, trigger or hat: seed it without firing a press.
                    *pad = Some(State { caps, buttons: init.dwButtons, axes, hat });
                    continue;
                }
                let was = pad.as_mut().expect("checked");
                let buttons = j.dwButtons;
                let changed = was.buttons ^ buttons;
                for b in 0..32 {
                    if changed & (1 << b) != 0 {
                        out.push((super::button(b), buttons & (1 << b) != 0));
                    }
                }
                was.buttons = buttons;
                let vals = axis_values(&j);
                for n in 0..NUM_AXES {
                    if !was.caps.axis_present[n] {
                        continue;
                    }
                    let (lo, hi) = was.caps.axis_range[n];
                    for ev in super::axis_moved(n as u32, &mut was.axes[n], super::normalize_axis(vals[n], lo, hi)).into_iter().flatten() {
                        out.push(ev);
                    }
                }
                if was.caps.has_pov {
                    // The hat in hundredths of a degree, 0 up and clockwise; 65535 (JOY_POVCENTERED) when centred.
                    let hat = super::hat_dir(j.dwPOV);
                    if hat != was.hat {
                        if let Some(h) = was.hat {
                            out.push((HAT_NAMES[h as usize].to_string(), false));
                        }
                        if let Some(h) = hat {
                            out.push((HAT_NAMES[h as usize].to_string(), true));
                        }
                        was.hat = hat;
                    }
                }
            }
            out
        }
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
mod sys {
    pub struct Pads;

    impl Pads {
        pub fn start() -> Pads {
            Pads
        }

        pub fn events(&mut self) -> Vec<(String, bool)> {
            Vec::new()
        }
    }
}

pub use sys::Pads;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stick_presses_and_lets_go_by_its_way() {
        let mut held = 0;
        assert_eq!(axis_moved(0, &mut held, -0.9), [Some(("Pad left".to_string(), true)), None]);
        assert_eq!(axis_moved(0, &mut held, -0.7), [None, None], "still left");
        assert_eq!(axis_moved(0, &mut held, -0.4), [None, None], "hysteresis holds left");
        assert_eq!(axis_moved(0, &mut held, 1.0), [Some(("Pad left".to_string(), false)), Some(("Pad right".to_string(), true))]);
        assert_eq!(axis_moved(0, &mut held, 0.1), [Some(("Pad right".to_string(), false)), None]);
        assert_eq!(axis_moved(4, &mut held, 0.6), [Some(("Pad axis 5+".to_string(), true)), None]);
        assert_eq!(button(0), "Pad button 1");
    }

    #[test]
    fn windows_axis_and_hat_helpers_handle_custom_ranges() {
        assert!((normalize_axis(32767, 0, 65535)).abs() < 1e-3);
        assert!((normalize_axis(128, 0, 255)).abs() < 0.01);
        assert_eq!(normalize_axis(0, 0, 0), -1.0, "degenerate range falls back to 0..=65535");
        assert_eq!(hat_dir(65535), None);
        assert_eq!([0, 9000, 18000, 27000, 36000].map(hat_dir), [Some(0), Some(1), Some(2), Some(3), Some(0)]);
    }
}
