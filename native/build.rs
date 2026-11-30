//! Compiles app.rc (icon + version info) with the Windows SDK rc.exe and links
//! the result into the exe. A missing SDK is a warning, never a failed build.

use std::path::{Path, PathBuf};
use std::process::Command;

fn find_rc() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("SP2YT_RC") {
        let p = PathBuf::from(p);
        if p.is_file() {
            return Some(p);
        }
    }
    let kits = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut versions: Vec<PathBuf> = std::fs::read_dir(kits)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir())
        .collect();
    versions.sort();
    versions.reverse();
    for v in versions {
        let rc = v.join("x64").join("rc.exe");
        if rc.is_file() {
            return Some(rc);
        }
    }
    None
}

fn main() {
    println!("cargo:rerun-if-changed=app.rc");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-env-changed=SP2YT_RC");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let Some(rc) = find_rc() else {
        refuse("rc.exe not found; the exe would ship without an icon or version");
        return;
    };
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let res = out.join("app.res");
    let status = Command::new(&rc)
        .args(["/nologo", "/fo"])
        .arg(&res)
        .arg("app.rc")
        .status();
    match status {
        Ok(s) if s.success() && res.is_file() => {
            println!("cargo:rustc-link-arg-bins={}", res.display());
        }
        Ok(s) => refuse(&format!(
            "rc.exe exited with {s}; the exe would ship without an icon or version"
        )),
        Err(e) => refuse(&format!(
            "could not run rc.exe: {e}; the exe would ship without an icon or version"
        )),
    }
}

fn refuse(reason: &str) {
    if std::env::var("PROFILE").as_deref() == Ok("release") {
        panic!("{reason}");
    }
    println!("cargo:warning={reason}; icon skipped in this debug build");
}
