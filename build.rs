//! Embeds assets/glint.ico as the Explorer icon of glint.exe on Windows MSVC builds.
//! Uses rc.exe from PATH or the newest Windows SDK; silently skipped when none is found.

use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/glint.rc");
    println!("cargo:rerun-if-changed=assets/glint.ico");
    let windows_msvc = env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    if !windows_msvc {
        return;
    }
    let Some(rc) = find_rc() else { return };
    let Some(out) = env::var_os("OUT_DIR").map(|d| PathBuf::from(d).join("glint.res")) else { return };
    let built = Command::new(rc)
        .args(["/nologo", "/fo"])
        .arg(&out)
        .arg("assets/glint.rc")
        .status()
        .is_ok_and(|s| s.success());
    if built {
        println!("cargo:rustc-link-arg-bins={}", out.display());
    }
}

fn find_rc() -> Option<PathBuf> {
    if Command::new("rc.exe").arg("/?").output().is_ok() {
        return Some(PathBuf::from("rc.exe"));
    }
    let kits = PathBuf::from(env::var_os("ProgramFiles(x86)")?).join("Windows Kits").join("10").join("bin");
    let mut found: Vec<PathBuf> = std::fs::read_dir(kits)
        .ok()?
        .flatten()
        .map(|e| e.path().join("x64").join("rc.exe"))
        .filter(|p| p.is_file())
        .collect();
    found.sort();
    found.pop()
}
