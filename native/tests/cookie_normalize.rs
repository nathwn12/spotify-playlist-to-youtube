//! The save path and the verify path must agree on what a cookie is; a lost
//! state must name itself; a failed commit must never destroy the live file.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use sp2yt::model::{Privacy, Settings, Store};
use sp2yt::store::{write_atomic_with, SqliteStore};
use sp2yt::youtube::check_cookie_local;

static SEQ: AtomicUsize = AtomicUsize::new(0);

struct Tmp(PathBuf);

impl Tmp {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "sp2yt-normalize-{}-{}-{}",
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

/// Three login rows, in both whitespace shapes a clipboard can produce.
fn export(sep: &str) -> String {
    let rows = [
        (
            ".music.youtube.com",
            "SAPISID",
            "fixture-sapisid-value-0001",
        ),
        (
            ".music.youtube.com",
            "__Secure-3PAPISID",
            "fixture-3papisid-value-0002",
        ),
        (".music.youtube.com", "SID", "fixture-sid-value-0003"),
    ];
    let mut s = String::from("# Netscape HTTP Cookie File\n");
    for (domain, name, value) in rows {
        s.push_str(&format!(
            "{domain}{sep}TRUE{sep}/{sep}TRUE{sep}2147483647{sep}{name}{sep}{value}\n"
        ));
    }
    s
}

fn saved_cookie(raw: &str) -> String {
    let t = Tmp::new("agree");
    let store = SqliteStore::open_in(t.path()).unwrap();
    store
        .vault_set("yt", raw, "manual")
        .unwrap_or_else(|e| panic!("vault_set rejected: {}", e.msg));
    store.vault_get("yt").expect("vault readback")
}

#[test]
fn space_flattened_export_is_saved_and_verified() {
    let raw = export(" ");
    let t = Tmp::new("flattened");
    let store = SqliteStore::open_in(t.path()).unwrap();
    store
        .vault_set("yt", &raw, "manual")
        .unwrap_or_else(|e| panic!("vault_set rejected: {}", e.msg));
    let saved = store.vault_get("yt").expect("vault readback");
    assert!(saved.contains("SAPISID="), "save lost the export: {saved}");
    check_cookie_local(&saved).unwrap_or_else(|e| panic!("saved form unverifiable: {}", e.msg));
    check_cookie_local(&raw).unwrap_or_else(|e| panic!("export unverifiable: {}", e.msg));
}

#[test]
fn tab_and_space_exports_agree() {
    let raw_tab = export("\t");
    let raw_space = export(" ");
    let tab = saved_cookie(&raw_tab);
    let space = saved_cookie(&raw_space);
    assert_eq!(tab, space, "whitespace forms saved differently");
    for (label, raw, saved) in [
        ("tab", raw_tab.as_str(), tab.as_str()),
        ("space", raw_space.as_str(), space.as_str()),
    ] {
        check_cookie_local(raw)
            .unwrap_or_else(|e| panic!("{} export unverifiable: {}", label, e.msg));
        check_cookie_local(saved)
            .unwrap_or_else(|e| panic!("{} save unverifiable: {}", label, e.msg));
    }
}

#[test]
fn truncated_db_fails_closed_with_a_named_loss() {
    let t = Tmp::new("truncated");
    {
        let store = SqliteStore::open_in(t.path()).unwrap();
        store.vault_set("yt", &export("\t"), "manual").unwrap();
        let mut settings = Settings::default();
        settings.privacy = Privacy::Public;
        store.save_settings(&settings).unwrap();
        store.log("before_truncation", "the vault had a cookie");
    }
    let db = t.path().join("native.db");
    assert!(
        fs::metadata(&db).unwrap().len() > 100,
        "fixture never wrote a db"
    );
    fs::write(&db, b"").unwrap();
    let err = match SqliteStore::open_in(t.path()) {
        Ok(_) => panic!("truncated db opened as fresh"),
        Err(e) => e,
    };
    let msg = err.msg.to_lowercase();
    for word in ["cookies", "settings", "log"] {
        assert!(msg.contains(word), "loss not named in {}", err.msg);
    }
    let audit = fs::read_to_string(t.path().join("native.log")).unwrap_or_default();
    assert!(
        audit.to_lowercase().contains("corrupt"),
        "no audit entry: {audit}"
    );

    let partial = Tmp::new("partial");
    {
        let store = SqliteStore::open_in(partial.path()).unwrap();
        store.vault_set("yt", &export("\t"), "manual").unwrap();
    }
    let partial_db = partial.path().join("native.db");
    let full = fs::metadata(&partial_db).unwrap().len() as usize;
    fs::write(&partial_db, vec![0u8; full / 2]).unwrap();
    match SqliteStore::open_in(partial.path()) {
        Ok(_) => panic!("half-written db opened as fresh"),
        Err(e) => assert!(
            e.msg.to_lowercase().contains("cookies"),
            "loss unnamed: {}",
            e.msg
        ),
    }
}

#[test]
fn failed_rename_keeps_the_live_target() {
    let t = Tmp::new("rename");
    let path = t.path().join("created.json");
    fs::write(&path, b"OLD-LIVE-BYTES").unwrap();
    let err = write_atomic_with(&path, b"NEW-LIVE-BYTES", |_, _| {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "forced rename failure",
        ))
    })
    .expect_err("a failed commit must be reported");
    assert!(err.to_string().contains("forced rename failure"));
    assert_eq!(
        fs::read(&path).unwrap(),
        b"OLD-LIVE-BYTES",
        "a failed write destroyed the live file"
    );
}
