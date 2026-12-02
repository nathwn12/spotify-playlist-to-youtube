//! Durable state: SQLite, DPAPI vault, settings, run record, search cache.

use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use rusqlite::{params, Connection, OptionalExtension};
use sha1::{Digest, Sha1};
use std::collections::HashMap;
use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};
use unicode_normalization::UnicodeNormalization;
use windows::core::PCWSTR;
use windows::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPT_INTEGER_BLOB,
};

use crate::model::{self, AppError, Candidate, Created, Privacy, Result, Settings, Store};

const YT_AUTH: [&str; 9] = [
    "SID",
    "HSID",
    "SSID",
    "APISID",
    "SAPISID",
    "__Secure-1PSID",
    "__Secure-3PSID",
    "__Secure-1PAPISID",
    "__Secure-3PAPISID",
];
const SP_AUTH: [&str; 2] = ["sp_dc", "sp_key"];
const COOKIE_MAX_FILES: usize = 200;
const COOKIE_MAX_READ: u64 = 200_000;
const COOKIE_MAX_SIZE: u64 = 1024 * 1024;
const CACHE_TTL_S: i64 = 14 * 24 * 3600;
const EMPTY_CACHE_TTL_S: i64 = 24 * 3600;
const CACHE_CAP: i64 = 50_000;
const LOG_CAP_BYTES: u64 = 1024 * 1024;
const LOG_KEEP_LINES: usize = 2_000;
pub const METRIC_LINE_MAX: usize = 120;

static METRIC_LOG_PATH: OnceLock<Mutex<PathBuf>> = OnceLock::new();

/// Point the file-only metric sink at a store directory.
pub fn set_metric_log_dir(dir: &Path) {
    let slot = METRIC_LOG_PATH.get_or_init(|| Mutex::new(PathBuf::new()));
    let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
    *guard = dir.join("native.log");
}

#[cfg(test)]
static METRIC_CAPTURE: Mutex<Option<Vec<String>>> = Mutex::new(None);

#[cfg(test)]
pub fn capture_metrics(on: bool) {
    let mut guard = METRIC_CAPTURE.lock().unwrap_or_else(|e| e.into_inner());
    *guard = if on { Some(Vec::new()) } else { None };
}

#[cfg(test)]
pub fn captured_metrics() -> Vec<String> {
    METRIC_CAPTURE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or_default()
}

/// Append a metric line to native.log only: no audit row, no DB mutex, no error to the caller.
pub fn metric_log(line: &str) {
    let text: String = line.chars().take(METRIC_LINE_MAX).collect();
    #[cfg(test)]
    if let Some(lines) = METRIC_CAPTURE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
    {
        lines.push(format!("metric {text}"));
    }
    let Some(slot) = METRIC_LOG_PATH.get() else {
        return;
    };
    let guard = slot.lock().unwrap_or_else(|e| e.into_inner());
    if guard.as_os_str().is_empty() {
        return;
    }
    mirror_log(
        &guard,
        &format!(
            "{} metric {}
",
            now(),
            text
        ),
    );
}

const SCHEMA_V1: &str = "
CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS vault (
    site TEXT PRIMARY KEY,
    blob TEXT NOT NULL,
    source TEXT NOT NULL DEFAULT '',
    at INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS created (
    spotify_id TEXT PRIMARY KEY,
    json TEXT NOT NULL,
    at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS search_cache (
    key TEXT PRIMARY KEY,
    json TEXT NOT NULL,
    at INTEGER NOT NULL,
    hits INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_search_cache_at ON search_cache(at);
CREATE TABLE IF NOT EXISTS audit (ts INTEGER NOT NULL, event TEXT NOT NULL, detail TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS idx_audit_ts ON audit(ts);
CREATE TABLE IF NOT EXISTS cookie_state (
    site TEXT PRIMARY KEY,
    hash TEXT NOT NULL,
    state TEXT NOT NULL,
    at INTEGER NOT NULL
);
";

#[link(name = "kernel32")]
extern "system" {
    fn LocalFree(hmem: isize) -> isize;
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn db_err(e: rusqlite::Error) -> AppError {
    AppError::unknown(format!("sqlite: {e}"))
}

// DPAPI owns the output buffer; it must be released with LocalFree, not the Rust allocator.
// Win32_System_Memory is not enabled on the windows crate, so the symbol is declared here.
fn dpapi_protect(data: &[u8]) -> Result<Vec<u8>> {
    unsafe {
        let input = CRYPT_INTEGER_BLOB {
            cbData: data.len() as u32,
            pbData: data.as_ptr() as *mut u8,
        };
        let mut output = CRYPT_INTEGER_BLOB::default();
        CryptProtectData(&input, PCWSTR::null(), None, None, None, 0, &mut output)
            .map_err(|e| AppError::unknown(format!("DPAPI protect: {e}")))?;
        let out = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData as isize);
        Ok(out)
    }
}

fn dpapi_unprotect(data: &[u8]) -> Result<Vec<u8>> {
    unsafe {
        let input = CRYPT_INTEGER_BLOB {
            cbData: data.len() as u32,
            pbData: data.as_ptr() as *mut u8,
        };
        let mut output = CRYPT_INTEGER_BLOB::default();
        CryptUnprotectData(&input, None, None, None, None, 0, &mut output)
            .map_err(|e| AppError::unknown(format!("DPAPI unprotect: {e}")))?;
        let out = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData as isize);
        Ok(out)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    Empty,
    Junk,
    Expired,
    Valid,
}

fn push_pair(pairs: &mut Vec<(String, String)>, k: String, v: String) {
    if let Some(entry) = pairs.iter_mut().find(|(name, _)| *name == k) {
        entry.1 = v;
    } else {
        pairs.push((k, v));
    }
}

/// A Netscape row is domain/flag/path/secure/expiry/name/value. Tabs or runs of
/// spaces both separate fields: a clipboard round trip flattens the tabs. A
/// space-separated row needs an integer expiry so a pasted name=value line is
/// never mistaken for one.
fn netscape_fields(line: &str) -> Option<Vec<String>> {
    let tabbed = line.contains('\t');
    let fields: Vec<String> = if tabbed {
        line.split('\t').map(str::to_string).collect()
    } else {
        line.split_whitespace().map(str::to_string).collect()
    };
    if fields.len() < 7 || (!tabbed && fields[4].trim().parse::<i64>().is_err()) {
        return None;
    }
    Some(fields)
}

fn cookie_names(raw: &str) -> Vec<String> {
    normalize_cookie(raw)
        .split(';')
        .filter_map(|part| part.split_once('=').map(|(k, _)| k.trim().to_string()))
        .filter(|k| !k.is_empty())
        .collect()
}

fn domain_matches(domain: &str, host: &str) -> bool {
    let d = domain.trim().trim_start_matches('.').to_lowercase();
    d == host || d.ends_with(&format!(".{host}"))
}

fn cookie_diagnostic(raw: &str, auth: &[&str]) -> String {
    let mut domains: Vec<String> = netscape_rows(raw)
        .iter()
        .map(|r| r[0].trim().to_string())
        .filter(|d| !d.is_empty())
        .collect();
    domains.sort();
    domains.dedup();
    let names = cookie_names(raw);
    let present: Vec<&str> = auth
        .iter()
        .copied()
        .filter(|a| names.iter().any(|n| n.as_str() == *a))
        .collect();
    format!(
        "found {} cookies on {} (cookies: {}); auth cookies present: {}",
        names.len(),
        if domains.is_empty() {
            "an unknown domain".to_string()
        } else {
            domains.join(", ")
        },
        if names.is_empty() {
            "none".to_string()
        } else {
            names.join(", ")
        },
        if present.is_empty() {
            "none".to_string()
        } else {
            present.join(", ")
        }
    )
}

pub fn normalize_cookie(raw: &str) -> String {
    if raw.is_empty() {
        return String::new();
    }
    let mut s = raw.trim().trim_matches('"').trim_matches('\'').to_string();
    if s.get(..7)
        .map(|h| h.eq_ignore_ascii_case("cookie:"))
        .unwrap_or(false)
    {
        s = s[7..].trim().to_string();
    }
    if !s.contains("# Netscape")
        && !s.contains('\t')
        && !s.contains('\n')
        && netscape_fields(&s).is_none()
    {
        return s;
    }
    let mut pairs: Vec<(String, String)> = Vec::new();
    for line in s.lines() {
        let mut line = line.trim();
        // Netscape files mark HttpOnly rows with a data prefix, not a comment.
        if let Some(rest) = line.strip_prefix("#HttpOnly_") {
            line = rest.trim();
        }
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line
            .get(..7)
            .map(|h| h.eq_ignore_ascii_case("cookie:"))
            .unwrap_or(false)
        {
            line = line[7..].trim();
        }
        if let Some(fields) = netscape_fields(line) {
            let name = fields[5].trim();
            let val = if line.contains('\t') {
                fields[6].trim().to_string()
            } else {
                fields[6..].join(" ")
            };
            if !name.is_empty() && !val.is_empty() && val != "__Host-" {
                push_pair(&mut pairs, name.to_string(), val);
            }
            continue;
        }
        if line.contains('=') && !line.contains("://") {
            for part in line.split(';') {
                let part = part.trim();
                if let Some((k, v)) = part.split_once('=') {
                    if !part.starts_with('#') && !k.trim().is_empty() {
                        push_pair(&mut pairs, k.trim().to_string(), v.trim().to_string());
                    }
                }
            }
        }
    }
    pairs
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("; ")
}

fn netscape_rows(raw: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    for line in raw.lines() {
        let mut line = line.trim().to_string();
        if let Some(rest) = line.strip_prefix("#HttpOnly_") {
            line = rest.trim().to_string();
        }
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(fields) = netscape_fields(&line) {
            rows.push(fields);
        }
    }
    rows
}

fn cookie_site(raw: &str, filename: &str) -> String {
    let names = cookie_names(raw);
    let rows = netscape_rows(raw);
    if names.iter().any(|n| YT_AUTH.contains(&n.as_str()))
        || rows.iter().any(|r| domain_matches(&r[0], "youtube.com"))
    {
        return "yt".into();
    }
    if names.iter().any(|n| SP_AUTH.contains(&n.as_str()))
        || rows.iter().any(|r| domain_matches(&r[0], "spotify.com"))
    {
        return "sp".into();
    }
    let f = filename.to_lowercase();
    if f.contains("music.youtube.com_cookies.txt") {
        return "yt".into();
    }
    if f.contains("spotify") {
        return "sp".into();
    }
    String::new()
}

fn cookie_shape(raw: &str, site: &str) -> (Shape, String, i64) {
    let auth: &[&str] = if site == "yt" { &YT_AUTH } else { &SP_AUTH };
    let diagnostic = cookie_diagnostic(raw, auth);
    let norm = normalize_cookie(raw);
    if norm.is_empty() {
        return (
            Shape::Empty,
            format!("no cookie pairs in the file; {diagnostic}"),
            0,
        );
    }
    let head: String = raw
        .trim()
        .chars()
        .take(400)
        .collect::<String>()
        .to_lowercase();
    if head.starts_with("<!doctype") || head.contains("<html") {
        return (
            Shape::Junk,
            format!("looks like an HTML page; {diagnostic}"),
            0,
        );
    }
    if head.starts_with('{') || head.starts_with('[') {
        return (Shape::Junk, format!("looks like JSON; {diagnostic}"), 0);
    }
    let pairs: Vec<(&str, &str)> = norm.split(';').filter_map(|p| p.split_once('=')).collect();
    if pairs.len() < 2 {
        return (
            Shape::Junk,
            format!("fewer than 2 name=value pairs; {diagnostic}"),
            0,
        );
    }
    let mine: Vec<(String, String)> = pairs
        .iter()
        .filter(|(k, _)| auth.contains(&k.trim()))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect();
    if mine.is_empty() {
        return (
            Shape::Junk,
            format!(
                "no login cookie for this site; {diagnostic}; expected one of {}",
                auth.join(", ")
            ),
            0,
        );
    }
    for (k, v) in &mine {
        if v.len() < 10 {
            return (
                Shape::Junk,
                format!("{k} is too short to be a cookie value; {diagnostic}"),
                0,
            );
        }
        if v.chars()
            .any(|c| c == '<' || c == '>' || c == '"' || c == '\'' || c.is_whitespace())
            || v.contains("...")
            || v.contains('…')
        {
            return (
                Shape::Junk,
                format!("{k} is a placeholder, not a cookie value; {diagnostic}"),
                0,
            );
        }
    }
    let mut exps: Vec<i64> = Vec::new();
    for r in netscape_rows(raw) {
        if auth.contains(&r[5].trim()) {
            if let Ok(e) = r[4].trim().parse::<i64>() {
                exps.push(e);
            }
        }
    }
    let max_exp = exps.iter().copied().max().unwrap_or(0);
    if !exps.is_empty() && !exps.contains(&0) && max_exp < now() {
        return (
            Shape::Expired,
            format!("its own expiry field is in the past; {diagnostic}"),
            max_exp,
        );
    }
    let exp = exps.into_iter().filter(|e| *e > 0).max().unwrap_or(0);
    (Shape::Valid, String::new(), exp)
}

fn cookie_hash(c: &str) -> String {
    let digest = Sha1::digest(normalize_cookie(c).as_bytes());
    digest.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

fn normalize_query(q: &str) -> String {
    q.nfc()
        .collect::<String>()
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// A cookie file found on disk, with only non-secret shape flags attached.
#[derive(Clone, Debug)]
pub struct DetectedCookie {
    pub site: String,
    pub name: String,
    pub path: PathBuf,
    pub raw: String,
    pub source: String,
    pub mtime: i64,
    pub expires_at: i64,
    pub len: usize,
    pub has_sapisid: bool,
    pub has_secure_3psid: bool,
}

fn home_dir() -> PathBuf {
    env::var_os("USERPROFILE")
        .or_else(|| env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn dir_source(d: &Path) -> String {
    match d
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_lowercase()
        .as_str()
    {
        "desktop" => "desktop".into(),
        "downloads" => "downloads".into(),
        _ => "extra".into(),
    }
}

fn disk_dirs() -> Vec<PathBuf> {
    let home = home_dir();
    vec![home.join("Desktop"), home.join("Downloads")]
        .into_iter()
        .filter(|path| path.is_dir())
        .collect()
}

fn scan_dirs(dirs: &[PathBuf]) -> Vec<DetectedCookie> {
    let mut out = Vec::new();
    let mut seen = 0usize;
    for d in dirs {
        let source = dir_source(d);
        let mut paths: Vec<PathBuf> = match fs::read_dir(d) {
            Ok(rd) => rd
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.is_file())
                .collect(),
            Err(_) => continue,
        };
        paths.sort();
        for p in paths {
            if seen >= COOKIE_MAX_FILES {
                break;
            }
            let name = match p.file_name().and_then(|n| n.to_str()) {
                Some(n) => n.to_string(),
                None => continue,
            };
            let low = name.to_lowercase();
            if !low.ends_with(".txt") && !low.ends_with(".cookies") {
                continue;
            }
            let meta = match fs::metadata(&p) {
                Ok(m) => m,
                Err(_) => continue,
            };
            if meta.len() > COOKIE_MAX_SIZE {
                continue;
            }
            let mut buf = Vec::new();
            let read = File::open(&p).and_then(|f| f.take(COOKIE_MAX_READ).read_to_end(&mut buf));
            let raw = match read {
                Ok(_) => String::from_utf8_lossy(&buf).into_owned(),
                Err(_) => continue,
            };
            seen += 1;
            let site = cookie_site(&raw, &name);
            if site.is_empty() {
                continue;
            }
            let (shape, _, expires_at) = cookie_shape(&raw, &site);
            if shape != Shape::Valid {
                continue;
            }
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let norm = normalize_cookie(&raw);
            let mut has_sapisid = false;
            let mut has_secure_3psid = false;
            for part in norm.split(';') {
                if let Some((k, _)) = part.split_once('=') {
                    match k.trim() {
                        "SAPISID" => has_sapisid = true,
                        "__Secure-3PAPISID" => has_secure_3psid = true,
                        _ => {}
                    }
                }
            }
            out.push(DetectedCookie {
                site,
                name,
                path: p,
                raw,
                source: source.clone(),
                mtime,
                expires_at,
                len: norm.len(),
                has_sapisid,
                has_secure_3psid,
            });
        }
    }
    out.sort_by(|a, b| {
        a.site
            .cmp(&b.site)
            .then(b.mtime.cmp(&a.mtime))
            .then(a.path.cmp(&b.path))
    });
    out
}

/// Finds plausible Spotify / YouTube Music cookie files on Desktop and Downloads.
/// Values stay inside the returned records; nothing here writes them to the log.
pub fn scan_disk_cookies() -> Vec<DetectedCookie> {
    scan_dirs(&disk_dirs())
}

/// Adopts a file the user picked, through a shared `Store` handle.
pub fn adopt_cookie(store: &dyn model::Store, d: &DetectedCookie) -> Result<()> {
    store.vault_set(&d.site, &d.raw, &d.source)
}

fn dir_writable(p: &Path) -> bool {
    if fs::create_dir_all(p).is_err() {
        return false;
    }
    let probe = p.join(".sp2yt-write-probe");
    match OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

fn data_dir() -> PathBuf {
    let base = env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let primary = base.join("sp2yt");
    if dir_writable(&primary) {
        return primary;
    }
    env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|p| p.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

fn migrate(conn: &mut Connection) -> Result<()> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS schema_version (version INTEGER NOT NULL);")
        .map_err(db_err)?;
    let version: i64 = conn
        .query_row(
            "SELECT COALESCE(MAX(version),0) FROM schema_version",
            [],
            |r| r.get(0),
        )
        .map_err(db_err)?;
    if version < 1 {
        let tx = conn.transaction().map_err(db_err)?;
        tx.execute_batch(SCHEMA_V1).map_err(db_err)?;
        tx.execute("INSERT INTO schema_version(version) VALUES (1)", [])
            .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
    }
    Ok(())
}

fn corrupt_db(dir: &Path, why: &str) -> AppError {
    let detail = format!(
        "native.db is {why}; saved cookies, settings, search cache and log could not be read; the file was left untouched"
    );
    mirror_log(
        &dir.join("native.log"),
        &format!("{} db_corrupt {}\n", now(), scrub_detail(&detail)),
    );
    AppError::unknown(format!(
        "saved cookies, settings, search cache and log could not be read: {why}; the damaged native.db was left untouched"
    ))
}

pub struct SqliteStore {
    conn: Mutex<Connection>,
    dir: PathBuf,
}

impl SqliteStore {
    fn lock(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn open_in(dir: &Path) -> Result<Arc<Self>> {
        fs::create_dir_all(dir).map_err(|e| AppError::unknown(format!("store directory: {e}")))?;
        set_metric_log_dir(dir);
        let db_path = dir.join("native.db");
        let existed = db_path.exists();
        let len = if existed {
            fs::metadata(&db_path).map(|m| m.len()).unwrap_or(0)
        } else {
            0
        };
        if existed && len < 100 {
            return Err(corrupt_db(dir, &format!("only {len} bytes long")));
        }
        let mut conn = Connection::open(&db_path).map_err(db_err)?;
        if existed {
            match conn.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0)) {
                Ok(v) if v.eq_ignore_ascii_case("ok") => {}
                Ok(v) => return Err(corrupt_db(dir, &format!("integrity check said {v}"))),
                Err(e) => return Err(corrupt_db(dir, &format!("integrity check failed: {e}"))),
            }
        }
        conn.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA busy_timeout=5000; PRAGMA synchronous=NORMAL;",
        )
        .map_err(db_err)?;
        migrate(&mut conn)?;
        Ok(Arc::new(SqliteStore {
            conn: Mutex::new(conn),
            dir: dir.to_path_buf(),
        }))
    }

    fn vault_at(&self, site: &str) -> Option<i64> {
        let db = self.lock();
        db.query_row("SELECT at FROM vault WHERE site=?1", params![site], |r| {
            r.get(0)
        })
        .optional()
        .ok()
        .flatten()
    }

    fn blocked_hash(&self, site: &str) -> Option<String> {
        let db = self.lock();
        db.query_row(
            "SELECT hash FROM cookie_state WHERE site=?1 AND state='removed'",
            params![site],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten()
    }

    fn is_blocked(&self, site: &str, hash: &str) -> bool {
        self.blocked_hash(site).as_deref() == Some(hash)
    }

    /// Puts a disk-detected cookie in the vault. Explicit user choice overrides a removal block.
    pub fn adopt_detected(&self, d: &DetectedCookie) -> Result<()> {
        if d.site != "sp" && d.site != "yt" {
            return Err(AppError::user("unknown cookie site"));
        }
        if cookie_shape(&d.raw, &d.site).0 != Shape::Valid {
            return Err(AppError::user("cookie is junk or expired"));
        }
        let norm = normalize_cookie(&d.raw);
        let blob = B64.encode(dpapi_protect(norm.as_bytes())?);
        let hash = cookie_hash(&norm);
        {
            let mut db = self.lock();
            let tx = db.transaction().map_err(db_err)?;
            tx.execute(
                "INSERT INTO vault(site,blob,source,at) VALUES(?1,?2,?3,?4)
                 ON CONFLICT(site) DO UPDATE SET blob=excluded.blob, source=excluded.source, at=excluded.at",
                params![d.site, blob, d.source, d.mtime],
            )
            .map_err(db_err)?;
            tx.execute(
                "INSERT INTO cookie_state(site,hash,state,at) VALUES(?1,?2,'unverified',0)
                 ON CONFLICT(site) DO UPDATE SET hash=excluded.hash, state='unverified', at=0",
                params![d.site, hash],
            )
            .map_err(db_err)?;
            tx.commit().map_err(db_err)?;
        }
        self.log(
            "relatch",
            &format!("{}:{} chars={}", d.site, d.name, norm.len()),
        );
        Ok(())
    }

    fn clear_watch_folder(&self) -> Result<()> {
        let mut settings = self.settings();
        if settings.watch_folder.take().is_some() {
            self.save_settings(&settings)?;
        }
        Ok(())
    }

    fn auto_adopt_in(&self, dirs: &[PathBuf]) -> Vec<String> {
        let mut best: HashMap<String, DetectedCookie> = HashMap::new();
        for c in scan_dirs(dirs) {
            match best.get(&c.site) {
                Some(prev) if prev.mtime >= c.mtime => {}
                _ => {
                    best.insert(c.site.clone(), c);
                }
            }
        }
        let mut refreshed = Vec::new();
        for (site, c) in best {
            let hash = cookie_hash(&c.raw);
            if self.is_blocked(&site, &hash) {
                continue;
            }
            if self
                .vault_at(&site)
                .map(|at| at >= c.mtime)
                .unwrap_or(false)
            {
                continue;
            }
            if self
                .vault_get(&site)
                .map(|cur| cookie_hash(&cur) == hash)
                .unwrap_or(false)
            {
                continue;
            }
            match self.adopt_detected(&c) {
                Ok(()) => refreshed.push(format!("{}:{}", site, c.name)),
                Err(e) => self.log("adopt_failed", &format!("{}:{} {}", site, c.name, e.msg)),
            }
        }
        refreshed
    }

}

fn scrub_detail(s: &str) -> String {
    s.split_whitespace()
        .map(|tok| {
            if let Some((k, v)) = tok.split_once('=') {
                if !k.is_empty()
                    && k.chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
                    && v.len() >= 8
                {
                    return format!("{}=<{}>", k, v.len());
                }
            }
            tok.to_string()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn mirror_log(path: &Path, line: &str) {
    let appended = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut f| f.write_all(line.as_bytes()));
    if appended.is_err() {
        return;
    }
    if fs::metadata(path).map(|m| m.len()).unwrap_or(0) <= LOG_CAP_BYTES {
        return;
    }
    let kept = fs::read_to_string(path).ok().and_then(|s| {
        let lines: Vec<&str> = s.lines().collect();
        if lines.len() <= LOG_KEEP_LINES {
            return None;
        }
        Some(format!(
            "{}\n",
            lines[lines.len() - LOG_KEEP_LINES..].join("\n")
        ))
    });
    if let Some(s) = kept {
        let _ = fs::write(path, s);
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_atomic_with(path, bytes, |from, to| fs::rename(from, to))
}

/// Test seam: the commit step is injectable so a failed rename is drivable headlessly.
pub fn write_atomic_with<F>(path: &Path, bytes: &[u8], commit: F) -> std::io::Result<()>
where
    F: Fn(&Path, &Path) -> std::io::Result<()>,
{
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    {
        let mut f = File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    match commit(&tmp, path) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            Err(e)
        }
    }
}

pub fn open() -> Result<Arc<dyn model::Store>> {
    let store = SqliteStore::open_in(&data_dir())?;
    store.clear_watch_folder()?;
    Ok(store)
}

impl model::Store for SqliteStore {
    fn settings(&self) -> Settings {
        let mut out = Settings::default();
        let db = self.lock();
        let mut st = match db.prepare_cached("SELECT key,value FROM settings") {
            Ok(s) => s,
            Err(_) => return out,
        };
        let rows = match st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        {
            Ok(it) => it.filter_map(|r| r.ok()).collect::<HashMap<_, _>>(),
            Err(_) => return out,
        };
        if let Some(v) = rows.get("privacy") {
            if let Ok(p) = serde_json::from_str::<Privacy>(v) {
                out.privacy = p;
            }
        }
        if let Some(v) = rows.get("watch_folder") {
            if let Ok(Some(w)) = serde_json::from_str::<Option<String>>(v) {
                out.watch_folder = Some(w);
            }
        }
        out
    }

    fn save_settings(&self, s: &Settings) -> Result<()> {
        let privacy = serde_json::to_string(&s.privacy)
            .map_err(|e| AppError::unknown(format!("settings: {e}")))?;
        let watch = serde_json::to_string(&s.watch_folder)
            .map_err(|e| AppError::unknown(format!("settings: {e}")))?;
        {
            let mut db = self.lock();
            let tx = db.transaction().map_err(db_err)?;
            for (k, v) in [("privacy", privacy), ("watch_folder", watch)] {
                tx.execute(
                    "INSERT INTO settings(key,value) VALUES(?1,?2)
                     ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                    params![k, v],
                )
                .map_err(db_err)?;
            }
            tx.commit().map_err(db_err)?;
        }
        Ok(())
    }

    fn vault_get(&self, site: &str) -> Option<String> {
        let blob: String = {
            let db = self.lock();
            db.query_row("SELECT blob FROM vault WHERE site=?1", params![site], |r| {
                r.get::<_, String>(0)
            })
            .optional()
            .ok()
            .flatten()
        }?;
        let bytes = B64.decode(blob).ok()?;
        let plain = dpapi_unprotect(&bytes).ok()?;
        String::from_utf8(plain).ok()
    }

    fn vault_set(&self, site: &str, cookie: &str, source: &str) -> Result<()> {
        let (shape, reason, _) = cookie_shape(cookie, site);
        if shape != Shape::Valid {
            return Err(AppError::user(format!("cookie rejected: {reason}")));
        }
        let norm = normalize_cookie(cookie);
        let blob = B64.encode(dpapi_protect(norm.as_bytes())?);
        let hash = cookie_hash(&norm);
        {
            let mut db = self.lock();
            let tx = db.transaction().map_err(db_err)?;
            tx.execute(
                "INSERT INTO vault(site,blob,source,at) VALUES(?1,?2,?3,?4)
                 ON CONFLICT(site) DO UPDATE SET blob=excluded.blob, source=excluded.source, at=excluded.at",
                params![site, blob, source, now()],
            )
            .map_err(db_err)?;
            tx.execute(
                "INSERT INTO cookie_state(site,hash,state,at) VALUES(?1,?2,'unverified',0)
                 ON CONFLICT(site) DO UPDATE SET hash=excluded.hash, state='unverified', at=0",
                params![site, hash],
            )
            .map_err(db_err)?;
            tx.commit().map_err(db_err)?;
        }
        self.log(
            "vault_set",
            &format!(
                "{site} chars={} flags={}",
                norm.len(),
                cookie_shape(&norm, site).0 == Shape::Valid
            ),
        );
        Ok(())
    }

    fn vault_remove(&self, site: &str) -> Result<()> {
        let held = self.vault_get(site).unwrap_or_default();
        let had_block = self.blocked_hash(site).is_some();
        {
            let mut db = self.lock();
            let tx = db.transaction().map_err(db_err)?;
            tx.execute("DELETE FROM vault WHERE site=?1", params![site])
                .map_err(db_err)?;
            if !held.is_empty() || !had_block {
                tx.execute(
                    "INSERT INTO cookie_state(site,hash,state,at) VALUES(?1,?2,'removed',?3)
                     ON CONFLICT(site) DO UPDATE SET hash=excluded.hash, state='removed', at=excluded.at",
                    params![site, cookie_hash(&held), now()],
                )
                .map_err(db_err)?;
            }
            tx.commit().map_err(db_err)?;
        }
        self.log("vault_remove", &format!("{site} chars={}", held.len()));
        Ok(())
    }

    fn created_load(&self, spotify_id: &str) -> Option<Created> {
        let json: String = {
            let db = self.lock();
            db.query_row(
                "SELECT json FROM created WHERE spotify_id=?1",
                params![spotify_id],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .ok()
            .flatten()
        }?;
        match serde_json::from_str::<Created>(&json) {
            Ok(c) => Some(c),
            Err(e) => {
                self.log(
                    "created_unreadable",
                    &format!("{spotify_id} bytes={} {e}", json.len()),
                );
                None
            }
        }
    }

    fn created_save(&self, c: &Created) -> Result<()> {
        let json = serde_json::to_string(c)
            .map_err(|e| AppError::unknown(format!("created record: {e}")))?;
        let mut refused = false;
        {
            let mut db = self.lock();
            let tx = db.transaction().map_err(db_err)?;
            let existing: Option<String> = tx
                .query_row(
                    "SELECT json FROM created WHERE spotify_id=?1",
                    params![c.spotify_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(db_err)?;
            if let Some(old) = existing {
                if serde_json::from_str::<Created>(&old).is_err() {
                    refused = true;
                }
            }
            if !refused {
                tx.execute(
                    "INSERT INTO created(spotify_id,json,at) VALUES(?1,?2,?3)
                     ON CONFLICT(spotify_id) DO UPDATE SET json=excluded.json, at=excluded.at",
                    params![c.spotify_id, json, now()],
                )
                .map_err(db_err)?;
            }
            tx.commit().map_err(db_err)?;
        }
        if refused {
            self.log(
                "created_save_refused",
                &format!("{} bytes={}", c.spotify_id, json.len()),
            );
            return Err(AppError::unknown(
                "created record unreadable; refusing to overwrite",
            ));
        }
        if write_atomic(&self.dir.join("created.json"), json.as_bytes()).is_err() {
            self.log(
                "created_mirror_failed",
                &format!("{} bytes={}", c.spotify_id, json.len()),
            );
        }
        self.log(
            "created_save",
            &format!("{} bytes={}", c.spotify_id, json.len()),
        );
        Ok(())
    }

    fn created_clear(&self, spotify_id: &str) -> Result<()> {
        {
            let db = self.lock();
            db.execute(
                "DELETE FROM created WHERE spotify_id=?1",
                params![spotify_id],
            )
            .map_err(db_err)?;
        }
        let mirror = self.dir.join("created.json");
        if let Ok(s) = fs::read_to_string(&mirror) {
            if let Ok(c) = serde_json::from_str::<Created>(&s) {
                if c.spotify_id == spotify_id {
                    let _ = fs::remove_file(&mirror);
                }
            }
        }
        self.log("created_clear", spotify_id);
        Ok(())
    }

    fn search_cache_get(&self, key: &str) -> Option<Vec<Candidate>> {
        let key = normalize_query(key);
        let (json, at): (String, i64) = {
            let db = self.lock();
            db.query_row(
                "SELECT json,at FROM search_cache WHERE key=?1",
                params![key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .ok()
            .flatten()?
        };
        let cands: Vec<Candidate> = match serde_json::from_str(&json) {
            Ok(v) => v,
            Err(_) => return None,
        };
        let ttl = if cands.is_empty() {
            EMPTY_CACHE_TTL_S
        } else {
            CACHE_TTL_S
        };
        if now().saturating_sub(at) > ttl {
            return None;
        }
        {
            let db = self.lock();
            let _ = db.execute(
                "UPDATE search_cache SET hits=hits+1 WHERE key=?1",
                params![key],
            );
        }
        Some(cands)
    }

    fn search_cache_put(&self, key: &str, cands: &[Candidate]) -> Result<()> {
        let key = normalize_query(key);
        let json =
            serde_json::to_string(cands).map_err(|e| AppError::unknown(format!("cache: {e}")))?;
        {
            let mut db = self.lock();
            let tx = db.transaction().map_err(db_err)?;
            tx.execute(
                "INSERT INTO search_cache(key,json,at,hits) VALUES(?1,?2,?3,0)
                 ON CONFLICT(key) DO UPDATE SET json=excluded.json, at=excluded.at, hits=0",
                params![key, json, now()],
            )
            .map_err(db_err)?;
            let count: i64 = tx
                .query_row("SELECT COUNT(*) FROM search_cache", [], |r| r.get(0))
                .map_err(db_err)?;
            if count > CACHE_CAP {
                tx.execute(
                    "DELETE FROM search_cache WHERE key IN
                     (SELECT key FROM search_cache ORDER BY at ASC LIMIT ?1)",
                    params![count - CACHE_CAP],
                )
                .map_err(db_err)?;
            }
            tx.commit().map_err(db_err)?;
        }
        Ok(())
    }

    fn log(&self, event: &str, detail: &str) {
        let detail = scrub_detail(detail);
        let ts = now();
        {
            let db = self.lock();
            let _ = db.execute(
                "INSERT INTO audit(ts,event,detail) VALUES(?1,?2,?3)",
                params![ts, event, detail],
            );
        }
        let chars: String = detail.chars().take(220).collect();
        mirror_log(
            &self.dir.join("native.log"),
            &format!("{ts} {event} {chars}\n"),
        );
    }

    fn log_tail(&self, n: usize) -> Vec<String> {
        let n = n.min(5000) as i64;
        let db = self.lock();
        let mut st = match db
            .prepare_cached("SELECT ts,event,detail FROM audit ORDER BY rowid DESC LIMIT ?1")
        {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        let rows = match st.query_map(params![n], |r| {
            Ok(format!(
                "{} {} {}",
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?
            ))
        }) {
            Ok(it) => it.filter_map(|r| r.ok()).collect::<Vec<_>>(),
            Err(_) => return Vec::new(),
        };
        rows.into_iter().rev().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static SEQ: AtomicUsize = AtomicUsize::new(0);

    struct Tmp(PathBuf);

    impl Tmp {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!(
                "sp2yt-store-{}-{}-{}",
                tag,
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::create_dir_all(&p);
            Self(p)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const YT_COOKIE: &str = "# Netscape HTTP Cookie File\n#HttpOnly_.music.youtube.com\tTRUE\t/\tTRUE\t2147483647\tSAPISID\tabcdefghijklmnopqrstuvwxyz123456\n.music.youtube.com\tTRUE\t/\tTRUE\t2147483647\t__Secure-3PAPISID\tzyxwvutsrqponmlkjihgfedcba654321\n";

    #[test]
    fn temp_dir_store_roundtrip() {
        let t = Tmp::new("roundtrip");
        let s = SqliteStore::open_in(t.path()).unwrap();
        assert_eq!(s.vault_get("yt"), None);
        s.vault_set("yt", YT_COOKIE, "manual").unwrap();
        let got = s.vault_get("yt").unwrap();
        assert!(got.contains("SAPISID=") && got.contains("__Secure-3PAPISID="));
        let mut c = Created::default();
        c.spotify_id = "abc".into();
        c.playlist_id = "PL1".into();
        c.plan = vec!["v1".into(), "v1".into()];
        c.complete = true;
        s.created_save(&c).unwrap();
        let back = s.created_load("abc").unwrap();
        assert_eq!(back.playlist_id, "PL1");
        assert_eq!(back.plan.len(), 2);
        assert!(back.complete);
        s.log("probe", "detail=short");
        assert!(s.log_tail(5).iter().any(|l| l.contains("probe")));
        s.created_clear("abc").unwrap();
        assert!(s.created_load("abc").is_none());
        s.vault_remove("yt").unwrap();
        assert!(s.vault_get("yt").is_none());
    }

    #[test]
    fn dpapi_roundtrip() {
        let data = b"sp2yt-dpapi-probe-abcdefghijklmnop";
        let enc = dpapi_protect(data).unwrap();
        assert_ne!(enc.as_slice(), data.as_slice());
        assert_eq!(dpapi_unprotect(&enc).unwrap(), data.to_vec());
        assert!(dpapi_unprotect(b"not-a-dpapi-blob").is_err());
    }

    #[test]
    fn removed_cookie_is_not_resurrected_by_auto_scan() {
        let t = Tmp::new("adopt");
        let desktop = t.path().join("Desktop");
        fs::create_dir_all(&desktop).unwrap();
        fs::write(desktop.join("music.youtube.com_cookies.txt"), YT_COOKIE).unwrap();
        let s = SqliteStore::open_in(t.path()).unwrap();
        let found = scan_dirs(&[desktop.clone()]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].site, "yt");
        assert!(found[0].has_sapisid && found[0].has_secure_3psid);
        s.adopt_detected(&found[0]).unwrap();
        assert!(s.vault_get("yt").is_some());
        s.vault_remove("yt").unwrap();
        assert!(s.vault_get("yt").is_none());
        let refreshed = s.auto_adopt_in(&[desktop.clone()]);
        assert!(refreshed.is_empty());
        assert!(s.vault_get("yt").is_none(), "a removed cookie came back");
        s.adopt_detected(&found[0]).unwrap();
        assert!(
            s.vault_get("yt").is_some(),
            "explicit use must be able to bring it back"
        );
    }

    #[test]
    fn corrupt_created_json_is_never_overwritten() {
        let t = Tmp::new("corrupt");
        let s = SqliteStore::open_in(t.path()).unwrap();
        {
            let db = s.lock();
            db.execute(
                "INSERT INTO created(spotify_id,json,at) VALUES('bad','{not json',0)",
                [],
            )
            .unwrap();
        }
        assert!(s.created_load("bad").is_none());
        let mut fresh = Created::default();
        fresh.spotify_id = "bad".into();
        fresh.title = "fresh".into();
        assert!(s.created_save(&fresh).is_err());
        let raw: String = {
            let db = s.lock();
            db.query_row("SELECT json FROM created WHERE spotify_id='bad'", [], |r| {
                r.get(0)
            })
            .unwrap()
        };
        assert_eq!(raw, "{not json");
        assert!(s
            .log_tail(20)
            .iter()
            .any(|l| l.contains("created_unreadable")));
    }

    #[test]
    fn cache_ttl_and_hit_counting() {
        let t = Tmp::new("cache");
        let s = SqliteStore::open_in(t.path()).unwrap();
        let c = Candidate {
            video_id: "v1".into(),
            title: "t".into(),
            ..Default::default()
        };
        s.search_cache_put("  Hello   World ", &[c.clone()])
            .unwrap();
        assert_eq!(s.search_cache_get("hello world").unwrap().len(), 1);
        assert_eq!(s.search_cache_get("HELLO WORLD").unwrap()[0].video_id, "v1");
        let hits: i64 = {
            let db = s.lock();
            db.query_row(
                "SELECT hits FROM search_cache WHERE key='hello world'",
                [],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!(hits, 2);
        {
            let db = s.lock();
            db.execute(
                "UPDATE search_cache SET at=?1 WHERE key='hello world'",
                params![now() - CACHE_TTL_S - 1],
            )
            .unwrap();
        }
        assert!(s.search_cache_get("hello world").is_none());
    }

    #[test]
    fn loading_clears_a_persisted_watch_folder() {
        let t = Tmp::new("watch-clear");
        let s = SqliteStore::open_in(t.path()).unwrap();
        let mut set = Settings::default();
        set.watch_folder = Some(t.path().join("watch").to_string_lossy().into_owned());
        s.save_settings(&set).unwrap();
        s.clear_watch_folder().unwrap();
        assert_eq!(s.settings().watch_folder, None);
        let reopened = SqliteStore::open_in(t.path()).unwrap();
        assert_eq!(reopened.settings().watch_folder, None);
    }

    #[test]
    fn save_settings_roundtrip() {
        let t = Tmp::new("settings");
        let s = SqliteStore::open_in(t.path()).unwrap();
        assert_eq!(s.settings().privacy, Privacy::Private);
        let mut set = Settings::default();
        set.privacy = Privacy::Public;
        set.watch_folder = Some(t.path().join("watch").to_string_lossy().into_owned());
        s.save_settings(&set).unwrap();
        let s2 = SqliteStore::open_in(t.path()).unwrap();
        assert_eq!(s2.settings().privacy, Privacy::Public);
        assert_eq!(s2.settings().watch_folder, set.watch_folder);
    }

    #[test]
    fn empty_cache_result_expires_in_one_day() {
        let t = Tmp::new("emptycache");
        let s = SqliteStore::open_in(t.path()).unwrap();
        s.search_cache_put("dead query", &[]).unwrap();
        assert!(s.search_cache_get("dead query").is_some());
        {
            let db = s.lock();
            db.execute(
                "UPDATE search_cache SET at=?1 WHERE key='dead query'",
                params![now() - EMPTY_CACHE_TTL_S - 1],
            )
            .unwrap();
        }
        assert!(s.search_cache_get("dead query").is_none());
        let rows: i64 = {
            let db = s.lock();
            db.query_row("SELECT COUNT(*) FROM search_cache", [], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(rows, 1, "expired row stays until the next put");
        s.search_cache_put(
            "dead query",
            &[Candidate {
                video_id: "v".into(),
                ..Default::default()
            }],
        )
        .unwrap();
        assert_eq!(s.search_cache_get("dead query").unwrap().len(), 1);
    }
}
