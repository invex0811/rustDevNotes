//! Log file with rotation: `devnotes.log`, then `devnotes.1.log` …
//! `devnotes.4.log`, at most 5 MB each.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use tracing::Level;

pub const MAX_FILE_BYTES: u64 = 5 * 1024 * 1024;
pub const MAX_FILES: usize = 5;
const STEM: &str = "devnotes";

/// A file writer that moves to a fresh file once the current one is full.
pub struct RotatingFile {
    dir: PathBuf,
    file: File,
    written: u64,
    max_bytes: u64,
    max_files: usize,
}

impl RotatingFile {
    pub fn open(dir: &Path, max_bytes: u64, max_files: usize) -> io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let path = file_path(dir, 0);
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let written = file.metadata()?.len();
        let mut this = Self {
            dir: dir.to_owned(),
            file,
            written,
            max_bytes,
            max_files: max_files.max(1),
        };
        if this.written >= this.max_bytes {
            this.rotate()?;
        }
        Ok(this)
    }

    fn rotate(&mut self) -> io::Result<()> {
        self.file.flush()?;
        let oldest = file_path(&self.dir, self.max_files - 1);
        if oldest.exists() {
            std::fs::remove_file(&oldest)?;
        }
        for index in (0..self.max_files - 1).rev() {
            let from = file_path(&self.dir, index);
            if from.exists() {
                std::fs::rename(&from, file_path(&self.dir, index + 1))?;
            }
        }
        self.file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(file_path(&self.dir, 0))?;
        self.written = 0;
        Ok(())
    }
}

impl Write for RotatingFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.written > 0 && self.written + buf.len() as u64 > self.max_bytes {
            self.rotate()?;
        }
        let n = self.file.write(buf)?;
        self.written += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

fn file_path(dir: &Path, index: usize) -> PathBuf {
    if index == 0 {
        dir.join(format!("{STEM}.log"))
    } else {
        dir.join(format!("{STEM}.{index}.log"))
    }
}

/// Sends `tracing` output to the log folder: `info` and above in release
/// builds, `debug` in debug builds. Logging problems never stop the program.
pub fn init(dir: &Path) {
    let level = if cfg!(debug_assertions) {
        Level::DEBUG
    } else {
        Level::INFO
    };
    match RotatingFile::open(dir, MAX_FILE_BYTES, MAX_FILES) {
        Ok(file) => {
            let _ = tracing_subscriber::fmt()
                .with_max_level(level)
                .with_ansi(false)
                .with_target(false)
                .with_writer(Mutex::new(file))
                .try_init();
        }
        Err(err) => {
            let _ = tracing_subscriber::fmt()
                .with_max_level(level)
                .with_writer(io::stderr)
                .try_init();
            tracing::warn!("log file unavailable: {err}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotates_and_keeps_a_limited_number_of_files() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut log = RotatingFile::open(dir.path(), 100, 3).expect("open");
        for _ in 0..20 {
            log.write_all(&[b'x'; 40]).expect("write");
        }
        log.flush().expect("flush");
        let mut names: Vec<String> = std::fs::read_dir(dir.path())
            .expect("list")
            .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["devnotes.1.log", "devnotes.2.log", "devnotes.log"]);
        for name in names {
            let len = std::fs::metadata(dir.path().join(name))
                .expect("meta")
                .len();
            assert!(len <= 100, "{len}");
        }
    }
}
