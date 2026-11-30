use std::path::PathBuf;
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use crate::model::{Result, SharedSpotify, SharedStore, SharedYt, TransferControl};
use crate::ui::logic::{blank_persisted, is_cookie_export, restore, Persisted};

pub const WIRED: bool = true;

pub type Detected = crate::store::DetectedCookie;

pub fn open_store() -> Result<SharedStore> {
    crate::store::open()
}

pub fn make_yt(store: SharedStore) -> SharedYt {
    Arc::new(crate::youtube::Client::new(store))
}

pub fn make_spotify() -> SharedSpotify {
    Arc::new(crate::spotify::SpotifyClient::new())
}

pub fn make_engine(
    store: SharedStore,
    yt: SharedYt,
    spotify: SharedSpotify,
) -> Arc<dyn TransferControl> {
    crate::engine::Engine::new(store, yt, spotify)
}

pub fn load_persisted() -> Persisted {
    match crate::load_queue().and_then(|text| serde_json::from_str::<Persisted>(&text).ok()) {
        Some(saved) => restore(&saved),
        None => blank_persisted(),
    }
}

pub fn save_persisted(state: &Persisted) {
    if let Ok(text) = serde_json::to_string(state) {
        let _ = crate::save_queue(&text);
    }
}

pub fn detected_cookie() -> Option<Detected> {
    crate::store::scan_disk_cookies()
        .into_iter()
        .find(|found| found.site == "yt")
}

pub fn adopt_cookie(store: &dyn crate::model::Store, found: &Detected) -> crate::model::Result<()> {
    crate::store::adopt_cookie(store, found)
}

pub fn store_paths_text() -> String {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let primary = base.join("sp2yt");
    let chosen = if writable(&primary) {
        primary
    } else {
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("."))
    };
    chosen.join("native.db").display().to_string()
}

fn writable(dir: &PathBuf) -> bool {
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(".sp2yt-write-probe");
    match std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

// Clipboard is read on a timer while the sheet is open. Tests inject text
// through this seam so no live clipboard is used as a fixture.
#[cfg(test)]
mod clipboard_test {
    use std::cell::RefCell;
    thread_local! {
        pub static TEXT: RefCell<Option<String>> = const { RefCell::new(None) };
    }
}

#[cfg(test)]
pub fn set_test_clipboard(text: Option<String>) {
    clipboard_test::TEXT.with(|slot| *slot.borrow_mut() = text);
}

#[cfg(not(test))]
#[link(name = "user32")]
extern "system" {
    fn OpenClipboard(owner: isize) -> i32;
    fn CloseClipboard() -> i32;
    fn GetClipboardData(format: u32) -> isize;
}

#[cfg(not(test))]
#[link(name = "kernel32")]
extern "system" {
    fn GlobalLock(handle: isize) -> *const u16;
    fn GlobalUnlock(handle: isize) -> i32;
}

pub fn clipboard_text() -> Option<String> {
    #[cfg(test)]
    {
        clipboard_test::TEXT.with(|slot| slot.borrow().clone())
    }
    #[cfg(not(test))]
    {
        const CF_UNICODETEXT: u32 = 13;
        unsafe {
            if OpenClipboard(0) == 0 {
                return None;
            }
            let handle = GetClipboardData(CF_UNICODETEXT);
            if handle == 0 {
                let _ = CloseClipboard();
                return None;
            }
            let chars = GlobalLock(handle);
            let text = if chars.is_null() {
                None
            } else {
                let mut len = 0usize;
                while *chars.add(len) != 0 && len < 1_000_000 {
                    len += 1;
                }
                Some(String::from_utf16_lossy(std::slice::from_raw_parts(
                    chars, len,
                )))
            };
            let _ = GlobalUnlock(handle);
            let _ = CloseClipboard();
            text
        }
    }
}

/// A disk hit plus the folders that were examined, so an empty result can
/// name its search instead of failing silently.
#[derive(Clone, Debug)]
pub struct Detection {
    pub found: Option<Detected>,
    pub searched: String,
}

fn watch_cookie(watch_folder: &str) -> Option<Detected> {
    let dir = PathBuf::from(watch_folder.trim());
    if !dir.is_dir() {
        return None;
    }
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .map(|ext| {
                        ext.eq_ignore_ascii_case("txt") || ext.eq_ignore_ascii_case("cookies")
                    })
                    .unwrap_or(false)
        })
        .collect();
    paths.sort();
    for path in paths {
        let meta = match std::fs::metadata(&path) {
            Ok(meta) => meta,
            Err(_) => continue,
        };
        if meta.len() > 200_000 {
            continue;
        }
        let raw = match std::fs::read_to_string(&path) {
            Ok(raw) => raw,
            Err(_) => continue,
        };
        if !is_cookie_export(&raw) {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_owned();
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let lower = raw.to_ascii_lowercase();
        return Some(Detected {
            site: "yt".to_owned(),
            name,
            path,
            raw,
            source: "extra".to_owned(),
            mtime,
            expires_at: 0,
            len: 0,
            has_sapisid: lower.contains("sapisid="),
            has_secure_3psid: lower.contains("__secure-3psid="),
        });
    }
    None
}

pub fn detect_cookie(watch_folder: &str) -> Detection {
    let found = detected_cookie().or_else(|| watch_cookie(watch_folder));
    let searched = crate::ui::logic::scan_report(watch_folder, found.is_some());
    Detection { found, searched }
}
