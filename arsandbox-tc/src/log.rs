// AR Sandbox TC: the log (part 6, program shell). Messages go to stderr and, once `init` ran, to the log file.
// Copyright (C) 2026 the AR Sandbox TC authors.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

static FILE: Mutex<Option<(File, PathBuf)>> = Mutex::new(None);

/// Started again, the old one kept as `<name>.old`, once it passes this size: at start and while running.
pub const MAX_LOG_BYTES: u64 = 4 << 20;

/// Opens the log file, appending to the last run's.
pub fn init(path: &Path) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut f = OpenOptions::new().create(true).append(true).open(path)?;
    keep_small(&mut f, path, MAX_LOG_BYTES);
    *FILE.lock().unwrap_or_else(PoisonError::into_inner) = Some((f, path.to_path_buf()));
    Ok(())
}

/// Starts `path` again once `f` has grown past `max` bytes: an error repeated for days must not fill the disk.
fn keep_small(f: &mut File, path: &Path, max: u64) {
    if f.metadata().is_ok_and(|m| m.len() > max) {
        let _ = std::fs::rename(path, path.with_extension("log.old"));
        // Where the rename failed, the file is emptied instead.
        if let Ok(new) = OpenOptions::new().create(true).write(true).truncate(true).open(path) {
            *f = new;
        }
    }
}

fn write(level: &str, msg: &str) {
    // Not `eprintln!`: it panics once the terminal that started the program is gone.
    let _ = writeln!(std::io::stderr(), "{msg}");
    if let Some((f, path)) = FILE.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let _ = writeln!(f, "{t} {level} {msg}");
        keep_small(f, path, MAX_LOG_BYTES);
    }
}

pub fn info(msg: &str) {
    write("info", msg);
}

pub fn warn(msg: &str) {
    write("warning", msg);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_log_past_its_size_starts_again_and_keeps_the_old_one() {
        let dir = std::env::temp_dir().join(format!("arsandbox-tc-log-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.log");
        let mut f = OpenOptions::new().create(true).write(true).truncate(true).open(&path).unwrap();
        f.write_all(&[b'x'; 100]).unwrap();
        keep_small(&mut f, &path, 200);
        writeln!(f, "still").unwrap();
        keep_small(&mut f, &path, 50);
        writeln!(f, "new").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new\n");
        assert_eq!(std::fs::metadata(dir.join("t.log.old")).unwrap().len(), 106);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
