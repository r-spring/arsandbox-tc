// AR Sandbox TC: where the program's files are, and keeping the screen on (part 6, program shell).
// Copyright (C) 2026 the AR Sandbox TC authors.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use crate::log;
use std::path::{Path, PathBuf};

/// The user's settings folder: `~/.config/arsandbox` on Linux (under `$XDG_CONFIG_HOME` when that is set, as the C++
/// package's launcher reads it), `%APPDATA%\arsandbox` on Windows. On Linux this is the folder where the C++ package
/// keeps a sandbox's BoxLayout.txt and ProjectorMatrix.dat, so they are used as they are.
pub fn settings_dir() -> PathBuf {
    #[cfg(windows)]
    let base = std::env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(not(windows))]
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));
    // shortcut: with no home folder at all, a folder in the current one; a login session always has one.
    base.unwrap_or_default().join("arsandbox")
}

pub fn settings_file() -> PathBuf {
    settings_dir().join("sandbox.toml")
}

pub fn log_file() -> PathBuf {
    settings_dir().join("arsandbox-tc.log")
}

/// The folders searched for the program's shaders and colour maps, in order: `share/` next to the executable, the
/// installed layout (`/usr/bin` with `/usr/share/arsandbox-tc`), then the source tree, for development runs.
pub fn share_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let exe = std::env::current_exe().ok();
    if let Some(bin) = exe.as_deref().and_then(Path::parent) {
        dirs.push(bin.join("share"));
        if let Some(prefix) = bin.parent() {
            dirs.push(prefix.join("share").join("arsandbox-tc"));
        }
    }
    dirs.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("share"));
    dirs
}

/// The first of `share_dirs()` that holds `name`, such as `Shaders/SurfaceDepthShader.vs`.
pub fn find_share(name: &str) -> Option<PathBuf> {
    share_dirs().into_iter().map(|d| d.join(name)).find(|p| p.exists())
}

/// Folders of the C++ package and of a source build that hold calibration files, read only, besides the settings
/// folder: the camera's calibration (IntrinsicParameters-<serial>.dat, depth correction), written by the package's
/// kinect-factory-calibration job, and by `KinectUtil getCalib` of a Vrui 14.1 / Kinect 5.1 build in /usr/local.
#[cfg(target_os = "linux")]
pub const CPP_CALIBRATION_DIRS: &[&str] = &["/var/lib/arsandbox/kinect", "/usr/local/etc/Vrui-14.1/Kinect-5.1"];
/// The C++ program never ran on Windows.
#[cfg(not(target_os = "linux"))]
pub const CPP_CALIBRATION_DIRS: &[&str] = &[];

/// On Windows, lets go of a console window that is the program's alone (it was started from the Start menu or a
/// shortcut): closing that window would end the sandbox. Started from a command prompt, the console is kept.
pub fn leave_own_console() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Console::{FreeConsole, GetConsoleProcessList};
        let mut ids = [0u32; 2];
        // SAFETY: the list has room for the 2 ids asked for; FreeConsole takes no arguments.
        if unsafe { GetConsoleProcessList(ids.as_mut_ptr(), 2) } == 1 {
            unsafe { FreeConsole() };
        }
    }
}

/// Keeps the screen on while held; hold it for the program's life.
#[must_use]
pub struct ScreenKeeper {
    #[cfg(target_os = "linux")]
    _bus: Option<zbus::blocking::Connection>,
}

/// Asks the desktop to keep the screen on, as bin/keep-screen-on.py does: org.freedesktop.ScreenSaver's Inhibit,
/// which the desktop drops when this connection closes. Failing is one line in the log; the sandbox runs anyway.
#[cfg(target_os = "linux")]
pub fn keep_screen_on() -> ScreenKeeper {
    const NAME: &str = "org.freedesktop.ScreenSaver";
    let bus = match zbus::blocking::Connection::session() {
        Ok(bus) => bus,
        Err(e) => {
            log::warn(&format!("The screen may go dark while the sandbox runs: there is no session bus ({e})."));
            return ScreenKeeper { _bus: None };
        }
    };
    let mut errors = Vec::new();
    for path in ["/org/freedesktop/ScreenSaver", "/ScreenSaver"] {
        match bus.call_method(Some(NAME), path, Some(NAME), "Inhibit", &("AR Sandbox TC", "The sandbox is running")) {
            Ok(_) => {
                log::info(&format!("The screen is kept on through {NAME} at {path}."));
                return ScreenKeeper { _bus: Some(bus) };
            }
            Err(e) => errors.push(format!("{path}: {e}")),
        }
    }
    log::warn(&format!("The screen may go dark while the sandbox runs: no screen-saver Inhibit worked ({}).", errors.join("; ")));
    ScreenKeeper { _bus: None }
}

/// Asks Windows to keep the screen on. It holds until the calling thread ends, so call it from the main thread.
#[cfg(windows)]
pub fn keep_screen_on() -> ScreenKeeper {
    use windows_sys::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED};
    // SAFETY: takes flags only.
    if unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED) } == 0 {
        log::warn("The screen may go dark while the sandbox runs: SetThreadExecutionState failed.");
    } else {
        log::info("The screen is kept on through SetThreadExecutionState.");
    }
    ScreenKeeper {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders() {
        assert!(settings_dir().ends_with("arsandbox"));
        assert_eq!(log_file().parent(), Some(settings_dir().as_path()));
        let dirs = share_dirs();
        assert_eq!(dirs.len(), 3);
        assert!(dirs[1].ends_with("share/arsandbox-tc"));
        assert_eq!(dirs[2], Path::new(env!("CARGO_MANIFEST_DIR")).join("share"));
        assert_eq!(find_share("no such file"), None);
    }
}
