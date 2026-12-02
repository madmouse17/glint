//! Crash log: a panic hook that appends every panic to `<data root>/logs/crash.log`, then runs
//! the hook it replaced (the default one prints the message). With `panic = "abort"` in release
//! the hook still runs before the process ends. DBX embedding installs its own hook later and
//! chains to this one.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Once;
use std::time::{SystemTime, UNIX_EPOCH};

use super::config::Settings;
use super::env::EnvPaths;

pub fn log_path(settings: &Settings) -> PathBuf {
    EnvPaths::new(&settings.env_root).logs().join("crash.log")
}

/// Call once at startup, before anything that may panic.
pub fn install() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let path = log_path(&Settings::load().0);
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let message = info
                .payload()
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
                .unwrap_or("(no message)");
            let location = info.location().map(|l| l.to_string()).unwrap_or_default();
            let backtrace = std::backtrace::Backtrace::force_capture();
            let _ = append(&path, &entry(message, &location, &backtrace.to_string()));
            previous(info);
        }));
    });
}

fn entry(message: &str, location: &str, backtrace: &str) -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let (y, m, d) = crate::civil_from_days((secs / 86_400) as i64);
    let rem = secs % 86_400;
    let thread = std::thread::current().name().unwrap_or("unnamed").to_string();
    format!(
        "=== {y:04}-{m:02}-{d:02} {:02}:{:02}:{:02} UTC  glint {}  {} {}\n\
         thread '{thread}' panicked at {location}:\n{message}\nbacktrace:\n{backtrace}\n",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60,
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
    )
}

fn append(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    OpenOptions::new().create(true).append(true).open(path)?.write_all(text.as_bytes())
}

/// Size and mtime of the log: changes whenever a crash is appended. `None` without a log.
pub fn stamp(path: &Path) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    let mtime = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs();
    Some(format!("{mtime}:{}", meta.len()))
}

/// The toast for a crash log written since `seen`, and the stamp to remember.
pub fn unseen(path: &Path, seen: &str) -> Option<(String, String)> {
    let now = stamp(path)?;
    (now != seen).then(|| (format!("glint crashed last time; details in {}", path.display()), now))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_and_unseen() {
        let text = entry("boom", "src/x.rs:1:2", "0: frame");
        assert!(text.starts_with("=== ") && text.contains(" UTC  glint "));
        assert!(text.contains("panicked at src/x.rs:1:2:\nboom\nbacktrace:\n0: frame"));

        let dir = std::env::temp_dir().join(format!("glint-crash-unit-{}", std::process::id()));
        let path = dir.join("logs").join("crash.log");
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(unseen(&path, ""), None, "no log, no toast");
        append(&path, &text).unwrap();
        let (toast, seen) = unseen(&path, "").expect("a new log is unseen");
        assert!(toast.contains("crash.log"));
        assert_eq!(unseen(&path, &seen), None, "seen once, quiet after");
        append(&path, &text).unwrap();
        assert!(unseen(&path, &seen).is_some(), "a second crash shows again");
        let _ = fs::remove_dir_all(&dir);
    }
}
