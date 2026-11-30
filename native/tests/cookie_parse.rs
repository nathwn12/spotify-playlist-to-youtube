//! Cookie paste and file-detection paths, driven through the public seams the UI calls:
//! Store::vault_set for a paste and scan_disk_cookies for a picked/detected file.
//! Values are never printed by these tests.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use sp2yt::model::Store;
use sp2yt::store::{scan_disk_cookies, DetectedCookie, SqliteStore};

static HOME_LOCK: Mutex<()> = Mutex::new(());
static SEQ: AtomicUsize = AtomicUsize::new(0);

struct Tmp(PathBuf);

impl Tmp {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "sp2yt-cookie-{}-{}-{}",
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

fn row(domain: &str, name: &str, value: &str) -> String {
    format!("{domain} TRUE / FALSE 2147483647 {name} {value}")
}

/// The owner's export: the tabs were flattened to spaces by a clipboard round trip.
fn owner_export() -> String {
    let mut s = String::from("# Netscape HTTP Cookie File\n");
    for (name, value) in [
        ("_ga", "GA1.2.123456789.1234567890=="),
        ("LOGIN_INFO", "fixture-login-info=one-equal"),
        ("HSID", "fixture-value-one-0001"),
        ("SSID", "fixture-value-two-0002"),
        ("APISID", "fixture-value-three-0003"),
        ("SAPISID", "fixture-value-four-0004"),
        ("__Secure-1PSID", "fixture-value-five-0005"),
        ("__Secure-3PSID", "fixture-value-six-0006"),
        ("SID", "fixture-value-seven-0007"),
        ("__Secure-3PAPISID", "fixture-value-eight-0008"),
    ] {
        s.push_str(&row(".youtube.com", name, value));
        s.push('\n');
    }
    s
}

/// Runs the real disk detector against a private HOME so no ambient file can leak in.
fn scan_from(raw: &str, filename: &str) -> Vec<DetectedCookie> {
    let _guard = HOME_LOCK.lock().unwrap();
    let t = Tmp::new("scan");
    let desktop = t.path().join("Desktop");
    fs::create_dir_all(&desktop).unwrap();
    fs::write(desktop.join(filename), raw).unwrap();
    let prior = std::env::var_os("USERPROFILE");
    std::env::set_var("USERPROFILE", t.path());
    let found = scan_disk_cookies();
    match prior {
        Some(v) => std::env::set_var("USERPROFILE", v),
        None => std::env::remove_var("USERPROFILE"),
    }
    found
}

fn paste(raw: &str, site: &str) -> String {
    let t = Tmp::new("paste");
    let store = SqliteStore::open_in(t.path()).unwrap();
    store
        .vault_set(site, raw, "manual")
        .unwrap_or_else(|e| panic!("paste rejected: {}", e.msg));
    store.vault_get(site).expect("vault readback")
}

#[test]
fn owner_space_flattened_export_is_accepted_by_paste_and_detected_as_youtube() {
    let raw = owner_export();
    let got = paste(&raw, "yt");
    for name in [
        "SAPISID",
        "SID",
        "HSID",
        "SSID",
        "APISID",
        "__Secure-1PSID",
        "__Secure-3PSID",
        "__Secure-3PAPISID",
    ] {
        assert!(got.contains(&format!("{name}=")), "missing {name}");
    }
    assert!(got.contains("LOGIN_INFO=fixture-login-info=one-equal"));
    let found = scan_from(&raw, "youtube_cookies.txt");
    assert_eq!(found.len(), 1, "detection dropped the pasted export");
    assert_eq!(found[0].site, "yt");
}

#[test]
fn tab_separated_file_form_still_works() {
    let raw = concat!(
        "# Netscape HTTP Cookie File\n",
        ".music.youtube.com\tTRUE\t/\tTRUE\t2147483647\tSAPISID\tabcdefghijklmnopqrst\n",
        "#HttpOnly_.music.youtube.com\tTRUE\t/\tTRUE\t2147483647\t__Secure-3PAPISID\tzyxwvutsrqponmlkjihg\n",
    );
    let found = scan_from(raw, "music.youtube.com_cookies.txt");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].site, "yt");
    assert!(found[0].has_sapisid && found[0].has_secure_3psid);
    let got = paste(raw, "yt");
    assert!(got.contains("SAPISID=") && got.contains("__Secure-3PAPISID="));
}

#[test]
fn crlf_rows_are_accepted() {
    let raw = owner_export().replace('\n', "\r\n");
    let got = paste(&raw, "yt");
    assert!(got.contains("SAPISID=") && got.contains("SID="));
    let found = scan_from(&raw, "youtube_cookies.txt");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].site, "yt");
}

#[test]
fn httponly_prefixed_rows_are_kept() {
    let raw = format!(
        "# Netscape HTTP Cookie File\n{}\n{}\n",
        row(
            "#HttpOnly_.youtube.com",
            "__Secure-3PSID",
            "fixture-value-one-0001"
        ),
        row(".youtube.com", "SAPISID", "fixture-value-two-0002"),
    );
    let got = paste(&raw, "yt");
    assert!(got.contains("__Secure-3PSID=") && got.contains("SAPISID="));
}

#[test]
fn value_with_equals_is_preserved() {
    let raw = format!(
        "{}\n{}\n",
        row(
            ".youtube.com",
            "LOGIN_INFO",
            "fixture-login-info=two-equals"
        ),
        row(".youtube.com", "SAPISID", "fixture-value-one-0001"),
    );
    let got = paste(&raw, "yt");
    assert!(got.contains("LOGIN_INFO=fixture-login-info=two-equals"));
}

#[test]
fn value_with_a_space_is_preserved() {
    let raw = format!(
        "{}\n{}\n",
        row(".youtube.com", "PREF", "some value here"),
        row(".youtube.com", "SAPISID", "fixture-value-one-0001"),
    );
    let got = paste(&raw, "yt");
    assert!(got.contains("PREF=some value here"));
}

#[test]
fn sid_family_without_sapisid_is_a_logged_in_session() {
    let raw = format!(
        "{}\n{}\n",
        row(".youtube.com", "SID", "fixture-value-one-0001"),
        row(".youtube.com", "HSID", "fixture-value-two-0002"),
    );
    let found = scan_from(&raw, "youtube_cookies.txt");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].site, "yt");
    let got = paste(&raw, "yt");
    assert!(got.contains("SID=") && got.contains("HSID="));
}

#[test]
fn plain_youtube_com_domain_is_accepted() {
    let raw = format!(
        "{}\n{}\n",
        row("youtube.com", "_ga", "GA1.2.123456789.1234567890"),
        row("youtube.com", "SAPISID", "fixture-value-one-0001"),
    );
    let found = scan_from(&raw, "youtube_cookies.txt");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].site, "yt");
    let got = paste(&raw, "yt");
    assert!(got.contains("SAPISID="));
}

#[test]
fn spotify_export_still_classifies_as_spotify() {
    let raw = format!(
        "# Netscape HTTP Cookie File\n{}\n{}\n",
        row(".spotify.com", "sp_dc", "fixture-value-one-0001"),
        row(".spotify.com", "sp_key", "fixture-value-two-0002"),
    );
    let found = scan_from(&raw, "spotify_cookies.txt");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].site, "sp");
    let got = paste(&raw, "sp");
    assert!(got.contains("sp_dc=") && got.contains("sp_key="));
}

#[test]
fn authless_cookie_is_refused_with_a_diagnostic() {
    let secret = "secret-fixture-1234567890";
    let raw = format!(
        "{}\n{}\n",
        row(".youtube.com", "_ga", secret),
        row(".youtube.com", "PREF", "fixture-value-two-0002"),
    );
    let t = Tmp::new("refuse");
    let store = SqliteStore::open_in(t.path()).unwrap();
    let err = store
        .vault_set("yt", &raw, "manual")
        .expect_err("must refuse");
    for expected in [
        "no login cookie for this site",
        ".youtube.com",
        "2 cookies",
        "_ga",
        "PREF",
        "SID",
        "HSID",
        "SSID",
        "APISID",
        "SAPISID",
        "__Secure-1PSID",
        "__Secure-3PSID",
        "__Secure-1PAPISID",
        "__Secure-3PAPISID",
    ] {
        assert!(
            err.msg.contains(expected),
            "missing {expected} in diagnostic"
        );
    }
    assert!(!err.msg.contains(secret), "a value leaked into the message");
}
