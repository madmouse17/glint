//! The panic hook: a debug `glint env` with `GLINT_TEST_PANIC` panics on purpose; the crash
//! lands in `<data root>/logs/crash.log` of a scratch root, and the default hook still runs.
#![cfg(all(feature = "gui", debug_assertions))]

use std::path::PathBuf;
use std::process::{Command, Stdio};

#[test]
fn panic_hook_writes_crash_log() {
    let root = std::env::temp_dir().join(format!("glint-crash-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_glint"));
    cmd.args(["env", "status"])
        .env("GLINT_TEST_PANIC", "1")
        .env("RUST_BACKTRACE", "0")
        .env("APPDATA", root.join("config"))
        .env("LOCALAPPDATA", root.join("local"))
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_DATA_HOME", root.join("local"))
        .env("HOME", root.join("home"))
        .stdin(Stdio::null());
    let out = cmd.output().unwrap();
    assert!(!out.status.success(), "a panic exits non-zero");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("GLINT_TEST_PANIC set"), "the previous hook still prints: {stderr}");

    let data: PathBuf = if cfg!(target_os = "macos") {
        root.join("home").join("Library").join("Application Support").join("glint")
    } else {
        root.join("local").join("glint")
    };
    let log = std::fs::read_to_string(data.join("logs").join("crash.log")).expect("crash.log written");
    assert!(log.contains(&format!("glint {}", env!("CARGO_PKG_VERSION"))), "{log}");
    assert!(log.contains("panicked at src") && log.contains("main.rs"), "{log}");
    assert!(log.contains("GLINT_TEST_PANIC set\nbacktrace:\n"), "{log}");
    assert!(log.contains(std::env::consts::OS) && log.contains(" UTC "), "{log}");
    let _ = std::fs::remove_dir_all(&root);
}
