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
    // The window's DLLs load on first use: `glint env exec` (every php/node shim call) and
    // `ls` never touch them, and loading them up front costs ~60 ms per start.
    for dll in ["opengl32", "uiautomationcore", "oleaut32", "ole32", "combase", "shell32", "imm32", "uxtheme", "dwmapi", "gdi32", "user32"] {
        println!("cargo:rustc-link-arg-bins=/DELAYLOAD:{dll}.dll");
    }
    println!("cargo:rustc-link-arg-bins=delayimp.lib");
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
