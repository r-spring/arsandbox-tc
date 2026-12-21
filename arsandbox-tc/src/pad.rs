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

/// An axis moved to `value` (-1 to 1) from the way it was held: the releases and presses that makes.
fn axis_moved(n: u32, held: &mut i8, value: f64) -> Vec<(String, bool)> {
    let way = if value <= -PRESSED { -1 } else if value >= PRESSED { 1 } else { 0 };
    let mut out = Vec::new();
    if way != *held {
        if *held != 0 {
            out.push((axis(n, *held), false));
        }
        if way != 0 {
            out.push((axis(n, way), true));
        }
        *held = way;
    }
    out
}

#[cfg(target_os = "linux")]
mod sys {
    use std::collections::{HashMap, HashSet};
    use std::io::Read;
    use std::path::PathBuf;
    use std::sync::mpsc::{channel, Receiver, Sender};
    use std::sync::{Arc, Mutex};

    pub struct Pads {
        rx: Receiver<(String, bool)>,
    }

    impl Pads {
        /// Looks for joysticks every two seconds and reads each one found on a thread of its own, until it goes.
        pub fn start() -> Pads {
            let (tx, rx) = channel();
            let open: Arc<Mutex<HashSet<PathBuf>>> = Arc::default();
            let _ = std::thread::Builder::new().name("pads".into()).spawn(move || loop {
                let found = std::fs::read_dir("/dev/input").into_iter().flatten().flatten().map(|e| e.path());
                for path in found.filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("js"))) {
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
                std::thread::sleep(std::time::Duration::from_secs(2));
            });
            Pads { rx }
        }

        pub fn events(&mut self) -> Vec<(String, bool)> {
            self.rx.try_iter().collect()
        }
    }

    /// Linux's `struct js_event`, 8 bytes, until the controller goes or nobody listens.
    fn read(mut file: std::fs::File, tx: &Sender<(String, bool)>) {
        let mut held: HashMap<u32, i8> = HashMap::new();
        let mut e = [0u8; 8];
        while file.read_exact(&mut e).is_ok() {
            let (value, kind, number) = (i16::from_le_bytes([e[4], e[5]]), e[6], u32::from(e[7]));
            // 0x80 marks the state sent on opening, not a press.
            let events = match kind {
                0x01 => vec![(super::button(number), value != 0)],
                0x02 => super::axis_moved(number, held.entry(number).or_default(), f64::from(value) / 32767.0),
                _ => continue,
            };
            if events.into_iter().any(|ev| tx.send(ev).is_err()) {
                return;
            }
        }
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn reads_presses_and_skips_the_opening_state() {
            // struct js_event: time (u32), value (i16), type (u8), number (u8).
            let ev = |value: i16, kind: u8, number: u8| [&0u32.to_le_bytes()[..], &value.to_le_bytes(), &[kind, number]].concat();
            let path = std::env::temp_dir().join(format!("tc-js-{}", std::process::id()));
            std::fs::write(&path, [ev(1, 0x81, 0), ev(1, 0x01, 2), ev(0, 0x01, 2), ev(-32767, 0x02, 1), ev(0, 0x02, 1)].concat()).unwrap();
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
    use windows_sys::Win32::Media::Multimedia::{joyGetPosEx, JOYINFOEX};

    /// mmsystem.h's JOY_RETURNALL: every axis, the hat and the buttons.
    const JOY_RETURNALL: u32 = 0xFF;

    /// Each joystick's buttons, stick (x, y) and hat as last read.
    #[derive(Default, Clone, Copy)]
    struct State {
        buttons: u32,
        axes: [i8; 2],
        hat: Option<u32>,
    }

    pub struct Pads {
        /// By joystick number; `None` when nothing is plugged in there.
        pads: Vec<Option<State>>,
        last_look: Option<Instant>,
    }

    fn read(id: u32) -> Option<JOYINFOEX> {
        let mut j = JOYINFOEX { dwSize: std::mem::size_of::<JOYINFOEX>() as u32, dwFlags: JOY_RETURNALL, ..Default::default() };
        (unsafe { joyGetPosEx(id, &mut j) } == 0).then_some(j)
    }

    impl Pads {
        pub fn start() -> Pads {
            Pads { pads: vec![None; 16], last_look: None }
        }

        /// Reads the joysticks plugged in; every two seconds also looks for new ones, as asking an empty number is slow.
        pub fn events(&mut self) -> Vec<(String, bool)> {
            let look = self.last_look.is_none_or(|t| t.elapsed() > Duration::from_secs(2));
            if look {
                self.last_look = Some(Instant::now());
            }
            let mut out = Vec::new();
            for (id, pad) in self.pads.iter_mut().enumerate() {
                if pad.is_none() && !look {
                    continue;
                }
                let Some(j) = read(id as u32) else {
                    *pad = None;
                    continue;
                };
                let was = pad.get_or_insert_with(|| {
                    crate::log::info(&format!("Controller {}", id + 1));
                    // Plugged in holding a button: that press counts once it is let go and pressed again.
                    State { buttons: j.dwButtons, ..State::default() }
                });
                let changed = was.buttons ^ j.dwButtons;
                for b in (0..32).filter(|b| changed & (1 << b) != 0) {
                    out.push((super::button(b), j.dwButtons & (1 << b) != 0));
                }
                was.buttons = j.dwButtons;
                for (n, v) in [j.dwXpos, j.dwYpos].into_iter().enumerate() {
                    out.extend(super::axis_moved(n as u32, &mut was.axes[n], v as f64 / 32767.5 - 1.0));
                }
                // The hat in hundredths of a degree, 0 up and clockwise; above 36000 when centred.
                let hat = (j.dwPOV <= 36000).then_some((j.dwPOV + 4500) / 9000 % 4);
                if hat != was.hat {
                    let name = |h: u32| ["Pad hat up", "Pad hat right", "Pad hat down", "Pad hat left"][h as usize].to_string();
                    out.extend(was.hat.map(|h| (name(h), false)));
                    out.extend(hat.map(|h| (name(h), true)));
                    was.hat = hat;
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
        assert_eq!(axis_moved(0, &mut held, -0.9), vec![("Pad left".to_string(), true)]);
        assert!(axis_moved(0, &mut held, -0.7).is_empty(), "still left");
        assert_eq!(axis_moved(0, &mut held, 1.0), vec![("Pad left".to_string(), false), ("Pad right".to_string(), true)]);
        assert_eq!(axis_moved(0, &mut held, 0.1), vec![("Pad right".to_string(), false)]);
        assert_eq!(axis_moved(4, &mut held, 0.6), vec![("Pad axis 5+".to_string(), true)]);
        assert_eq!(button(0), "Pad button 1");
    }
}
