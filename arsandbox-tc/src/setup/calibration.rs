// AR Sandbox TC: keep the projector matrix and its window dimensions together.
// Copyright (C) 2026 the AR Sandbox TC authors. GPL 2 or later. See COPYING.

use super::projector;
use crate::{dump, geom::Mat4};
use std::{fs, io, path::Path};

pub const WINDOW_FILE: &str = "projector-window.txt";
const PENDING: &str = "projector-window.txt.pending";

/// Stage the dimensions first. If interrupted between the two replacements, the pending
/// file tells readers that the old dimensions cannot be trusted with the matrix on disk.
pub fn save(path: &Path, dir: &Path, matrix: &Mat4, window: (u32, u32), monitor: &str) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let pending = dir.join(PENDING);
    let target = dir.join(WINDOW_FILE);
    if target.is_dir() {
        return Err(io::Error::other(format!("{} is a directory", target.display())));
    }
    let text = format!("window {} {}\nscreen {monitor}\n", window.0, window.1);
    let previous = fs::read(path).ok();
    let interrupted = pending.try_exists()?;
    dump::write_atomic(&pending, text.as_bytes(), &[])?;
    if let Err(error) = projector::write_matrix(path, matrix) {
        // A failed backup or temporary write leaves the earlier calibration usable.
        if !interrupted && previous.is_some() && fs::read(path).ok() == previous {
            fs::remove_file(&pending)?;
        }
        return Err(error);
    }
    fs::rename(pending, target)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Window(usize, usize);

impl Window {
    fn parse(text: &str) -> Option<Self> {
        let line = text.lines().find_map(|l| l.strip_prefix("window "))?;
        let (w, h) = line.trim().split_once(' ')?;
        Some(Self(w.parse().ok()?, h.trim().parse().ok()?))
    }

    pub fn warning(self, viewport: (usize, usize)) -> Option<String> {
        ((self.0, self.1) != viewport).then(|| {
            format!(
                "The projector was set up in a {}x{} window, but this one is {}x{}: the picture will not line up with \
                 the sand. Run the set-up again.",
                self.0, self.1, viewport.0, viewport.1
            )
        })
    }
}

/// An explicitly selected matrix has no associated settings directory. Older setups may
/// have a matrix without any window file.
pub fn load(path: &Path, dir: Option<&Path>) -> io::Result<(Mat4, Option<Window>)> {
    let matrix = projector::read_matrix(path)?;
    let Some(dir) = dir else { return Ok((matrix, None)) };
    if dir.join(PENDING).try_exists()? {
        return Err(io::Error::other("Projector calibration save was interrupted. Run the set-up again."));
    }
    let window = match fs::read_to_string(dir.join(WINDOW_FILE)) {
        Ok(text) => Window::parse(&text),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    Ok((matrix, window))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::IDENTITY;

    #[test]
    fn legacy_and_interrupted_saves_and_explicit_matrices() {
        let dir = std::env::temp_dir().join(format!("tc-paired-calibration-{}", std::process::id()));
        let path = dir.join("matrix.dat");
        projector::write_matrix(&path, &IDENTITY).unwrap();
        assert_eq!(load(&path, Some(&dir)).unwrap().1, None);
        save(&path, &dir, &IDENTITY, (1600, 1200), "DP-2").unwrap();
        let window = load(&path, Some(&dir)).unwrap().1.unwrap();
        assert_eq!(window.warning((1600, 1200)), None);
        assert!(window.warning((1920, 1080)).unwrap().contains("1600x1200 window, but this one is 1920x1080"));
        let blocked = dir.join("matrix.dat.tmp");
        fs::create_dir(&blocked).unwrap();
        assert!(save(&path, &dir, &IDENTITY, (800, 600), "DP-2").is_err());
        assert_eq!(load(&path, Some(&dir)).unwrap().1, Some(window));
        fs::remove_dir(blocked).unwrap();
        fs::write(dir.join(PENDING), "window 800 600\n").unwrap();
        assert!(load(&path, Some(&dir)).is_err());
        assert_eq!(load(&path, None).unwrap(), (IDENTITY, None));
        save(&path, &dir, &IDENTITY, (800, 600), "DP-2").unwrap();
        assert_eq!(load(&path, Some(&dir)).unwrap().1, Some(Window(800, 600)));
        fs::remove_dir_all(dir).unwrap();
    }
}
