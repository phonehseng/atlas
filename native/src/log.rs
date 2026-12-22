//! a small log file, so a problem on someone's pc can be looked up afterwards
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// past this size the file starts over, and the previous one is kept beside it
const LARGEST: u64 = 512 * 1024;
static FILE: OnceLock<PathBuf> = OnceLock::new();

pub fn start(folder: &Path) {
    let folder = folder.join("logs");
    let _ = std::fs::create_dir_all(&folder);
    let file = folder.join("atlas.log");
    if std::fs::metadata(&file).is_ok_and(|meta| meta.len() > LARGEST) {
        let _ = std::fs::rename(&file, folder.join("atlas.old.log"));
    }
    let _ = FILE.set(file);
    std::panic::set_hook(Box::new(|info| write(&format!("crash: {info}"))));
    write(&format!("atlas {} started", env!("CARGO_PKG_VERSION")));
}

pub fn write(line: &str) {
    if let Some(file) = FILE.get()
        && let Ok(mut out) = std::fs::OpenOptions::new().create(true).append(true).open(file)
    {
        let _ = writeln!(out, "{:.1} {line}", crate::library::now());
    }
}
