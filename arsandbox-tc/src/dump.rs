// AR Sandbox TC: the dump format shared with the C++ reference build (docs/results/G0-2026-12-20.md, "The dumps").
// Copyright (C) 2026 the AR Sandbox TC authors.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Saves a set-up file: an existing one is first copied to `<path>.bak-<date>-<time>` (a second save within the same
/// second keeps the first copy), then the new one goes in through `write_atomic` and must read back exactly. `what`
/// names the file in messages; `now` is seconds since 1970.
pub fn save_keeping_old(path: &Path, bytes: &[u8], what: &str, now: u64) -> io::Result<()> {
    let context = |msg: String| move |e: io::Error| io::Error::new(e.kind(), format!("{msg}: {e}"));
    if let Some(folder) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(folder).map_err(context(format!("cannot create {}", folder.display())))?;
    }
    if path.exists() {
        let mut bak = path.as_os_str().to_owned();
        bak.push(format!(".bak-{}", stamp(now)));
        let bak = PathBuf::from(bak);
        if !bak.exists() {
            std::fs::copy(path, &bak).map_err(context(format!("cannot keep the old {what} as {}", bak.display())))?;
        }
        crate::log::info(&format!("kept the old {what} as {}", bak.display()));
    }
    write_atomic(path, bytes, &[])?;
    if std::fs::read(path).map_err(context(format!("cannot read back {}", path.display())))? != bytes {
        return Err(io::Error::other(format!("{} does not read back as written.", path.display())));
    }
    Ok(())
}

/// Seconds since 1970, now.
pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// `YYYYmmdd-HHMMSS` of seconds since 1970, with the civil date by H. Hinnant's civil_from_days.
// shortcut: UTC, as std knows no time zones; the Python box tool names its copies in local time.
pub fn stamp(secs: u64) -> String {
    let (days, s) = (secs / 86_400, secs % 86_400);
    let z = days + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = era * 400 + yoe + u64::from(month <= 2);
    format!("{year:04}{month:02}{day:02}-{:02}{:02}{:02}", s / 3600, s / 60 % 60, s % 60)
}

/// Writes `data` to `<file>.tmp`, then renames it, so a reader never sees half a file.
pub fn write_atomic(path: &Path, header: &[u8], data: &[u8]) -> io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = std::path::PathBuf::from(tmp);
    let r = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(header)?;
        f.write_all(data)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r.map_err(|e| io::Error::new(e.kind(), format!("cannot write {}: {e}", path.display())))
}

/// `ARSANDBOX-DUMP 1`: five text lines, then `w*h` little-endian 32-bit floats, row 0 first.
pub fn write(path: &Path, kind: &str, width: usize, height: usize, frame: u64, values: &[f32]) -> io::Result<()> {
    assert_eq!(values.len(), width * height);
    let header = format!("ARSANDBOX-DUMP 1\nkind {kind}\nsize {width} {height}\nframe {frame}\nend\n");
    let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
    write_atomic(path, header.as_bytes(), &bytes)
}

pub struct Dump {
    pub kind: String,
    pub width: usize,
    pub height: usize,
    pub frame: u64,
    pub values: Vec<f32>,
}

pub fn read(path: &Path) -> io::Result<Dump> {
    let bytes = std::fs::read(path)?;
    let bad = |m: &str| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {m}", path.display()));
    let mut pos = 0;
    let mut lines = Vec::new();
    while lines.len() < 5 {
        let end = bytes[pos..].iter().position(|b| *b == b'\n').ok_or_else(|| bad("header is cut short"))?;
        lines.push(String::from_utf8_lossy(&bytes[pos..pos + end]).to_string());
        pos += end + 1;
    }
    if lines[0] != "ARSANDBOX-DUMP 1" || lines[4] != "end" {
        return Err(bad("not an ARSANDBOX-DUMP 1 file"));
    }
    let kind = lines[1].strip_prefix("kind ").ok_or_else(|| bad("no kind line"))?.to_string();
    let size: Vec<usize> = lines[2].strip_prefix("size ").unwrap_or("").split(' ').filter_map(|s| s.parse().ok()).collect();
    let frame = lines[3].strip_prefix("frame ").and_then(|s| s.parse().ok()).ok_or_else(|| bad("no frame line"))?;
    if size.len() != 2 || bytes.len() - pos != size[0] * size[1] * 4 {
        return Err(bad("size line does not match the data"));
    }
    let values = bytes[pos..].chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    Ok(Dump { kind, width: size[0], height: size[1], frame, values })
}

#[cfg(test)]
mod tests {
    #[test]
    fn backup_names_are_dated() {
        // time.strftime("%Y%m%d-%H%M%S", time.gmtime(secs)) in Python.
        for (secs, want) in [
            (0, "19700101-000000"),
            (951_782_400, "20000229-000000"),
            (1_709_164_800, "20240229-000000"),
            (1_709_251_198, "20240229-235958"),
            (1_797_625_800, "20261218-203000"),
            (1_797_782_399, "20261220-155959"),
            (4_102_444_799, "20991231-235959"),
            (4_107_542_400, "21000301-000000"),
        ] {
            assert_eq!(super::stamp(secs), want);
        }
    }

    #[test]
    fn round_trip() {
        let dir = std::env::temp_dir().join(format!("tc-dump-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.dump");
        super::write(&p, "water", 2, 1, 7, &[1.5, -2.0]).unwrap();
        let d = super::read(&p).unwrap();
        assert_eq!((d.kind.as_str(), d.width, d.height, d.frame, d.values), ("water", 2, 1, 7, vec![1.5, -2.0]));
        assert_eq!(std::fs::read(&p).unwrap().len(), 49 + 8);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
