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

/// milliseconds since windows started this program, to notice when starting gets slower
pub fn age() -> u64 {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let (mut born, mut unused) = (FILETIME::default(), [FILETIME::default(); 3]);
    let [end, kernel, user] = &mut unused;
    let ticks = |time: FILETIME| (time.dwHighDateTime as u64) << 32 | time.dwLowDateTime as u64;
    match unsafe { GetProcessTimes(GetCurrentProcess(), &mut born, end, kernel, user) } {
        Ok(()) => ticks(unsafe { GetSystemTimeAsFileTime() }).saturating_sub(ticks(born)) / 10_000,
        Err(_) => 0,
    }
}

pub fn write(line: &str) {
    if let Some(file) = FILE.get()
        && let Ok(mut out) = std::fs::OpenOptions::new().create(true).append(true).open(file)
    {
        // in one go, so lines from two threads don't end up inside each other
        let _ = out.write_all(format!("{:.1} {line}\n", crate::library::now()).as_bytes());
    }
}
