#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod engine;
mod matching;
mod model;
mod spotify;
mod store;
mod ui;
mod youtube;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn main() -> eframe::Result<()> {
    ui::run()
}

pub(crate) fn log_line(line: &str) {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    // Never write to the process working directory: when the exe lives on the
    // Desktop, CWD is the Desktop and the log would litter it. The store keeps
    // its own ring-buffered copy beside the database; this is the debug trail.
    let path = queue_dir().join("sp2yt-debug.log");
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(file, "{} {}", millis, line);
    }
}

pub(crate) fn open_url(url: &str) {
    #[cfg(windows)]
    {
        // cmd's start treats its first quoted argument as the window title.
        let _ = Command::new("cmd").args(["/c", "start", "", url]).spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = Command::new("xdg-open").arg(url).spawn();
    }
}

pub(crate) fn read_text_file(path: &Path) -> std::io::Result<String> {
    std::fs::read_to_string(path)
}

pub(crate) fn smoke_mode() -> bool {
    std::env::args().any(|arg| arg == "--smoke")
}

pub(crate) fn demo_mode() -> bool {
    std::env::args().any(|arg| arg == "--demo")
}

fn queue_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let primary = base.join("sp2yt");
    if std::fs::create_dir_all(&primary).is_ok() {
        return primary;
    }
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."))
}

pub(crate) fn queue_file_path() -> PathBuf {
    queue_dir().join("queue.json")
}

pub(crate) fn load_queue() -> Option<String> {
    std::fs::read_to_string(queue_file_path()).ok()
}

pub(crate) fn save_queue(text: &str) -> std::io::Result<()> {
    let dir = queue_dir();
    let temp = dir.join("queue.json.tmp");
    std::fs::write(&temp, text)?;
    std::fs::rename(&temp, queue_file_path())
}

fn cover_dir() -> PathBuf {
    queue_dir().join("covers")
}

pub(crate) fn cover_path(name: &str) -> PathBuf {
    cover_dir().join(name)
}

pub(crate) fn save_cover(name: &str, bytes: &[u8]) -> std::io::Result<()> {
    let dir = cover_dir();
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join(name), bytes)
}

pub(crate) fn load_cover(name: &str) -> Option<Vec<u8>> {
    std::fs::read(cover_path(name)).ok()
}

pub(crate) fn save_accent(cover_name: &str, rgb: &[u8; 3]) -> std::io::Result<()> {
    let path = cover_dir().join(Path::new(cover_name).with_extension("json"));
    std::fs::write(path, serde_json::to_string(rgb).unwrap_or_default())
}

pub(crate) fn load_accent(cover_name: &str) -> Option<[u8; 3]> {
    let path = cover_dir().join(Path::new(cover_name).with_extension("json"));
    let text = std::fs::read_to_string(path).ok()?;
    let rgb: [u8; 3] = serde_json::from_str(&text).ok()?;
    Some(rgb)
}

pub(crate) fn cover_dir_display() -> String {
    cover_dir().display().to_string()
}

pub(crate) fn cover_file_count() -> usize {
    std::fs::read_dir(cover_dir())
        .map(|entries| {
            entries
                .filter(|entry| {
                    entry
                        .as_ref()
                        .map(|e| e.path().extension().map(|x| x == "png").unwrap_or(false))
                        .unwrap_or(false)
                })
                .count()
        })
        .unwrap_or(0)
}
