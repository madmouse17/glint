//! Laravel Octane on a site: which server it is set up for, what the project's composer.json
//! requires of PHP, the commands that install it (run in the site's tool environment, output
//! shown in a log panel), and what Swoole needs on this OS.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;

use serde_json::Value;

/// Octane's application servers, as `--server=` spells them.
pub const SERVERS: [&str; 4] = ["frankenphp", "roadrunner", "swoole", "openswoole"];

/// The port `octane:start` listens on for a RoadRunner/Swoole site behind a proxy site.
pub const PORT: u16 = 8000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// `laravel/octane` is not in composer.json.
    Missing,
    /// Required; the server from `.env` `OCTANE_SERVER`, else `config/octane.php` (None when unset).
    Installed(Option<String>),
}

impl State {
    pub fn label(&self) -> String {
        match self {
            Self::Missing => String::from("Octane: not installed"),
            Self::Installed(Some(server)) => format!("Octane: installed ({server})"),
            Self::Installed(None) => String::from("Octane: installed (no server configured; run octane:install)"),
        }
    }

    pub fn server(&self) -> Option<&str> {
        match self {
            Self::Installed(Some(s)) => Some(s),
            _ => None,
        }
    }
}

fn composer(project: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(project.join("composer.json")).ok()?).ok()
}

/// Octane's state of a Laravel project folder.
pub fn detect(project: &Path) -> State {
    let has = composer(project).is_some_and(|json| {
        ["require", "require-dev"].iter().any(|k| json.get(k).and_then(|d| d.get("laravel/octane")).is_some())
    });
    if !has {
        return State::Missing;
    }
    let env = std::fs::read_to_string(project.join(".env")).unwrap_or_default();
    let config = std::fs::read_to_string(project.join("config").join("octane.php")).unwrap_or_default();
    State::Installed(env_server(&env).or_else(|| config_server(&config)))
}

/// `OCTANE_SERVER=frankenphp` in a `.env` file.
pub fn env_server(env: &str) -> Option<String> {
    env.lines()
        .filter_map(|l| l.trim().strip_prefix("OCTANE_SERVER="))
        .map(|v| v.trim().trim_matches(['"', '\'']).to_ascii_lowercase())
        .find(|v| SERVERS.contains(&v.as_str()))
}

/// `'server' => env('OCTANE_SERVER', 'roadrunner')` (or a plain string) in `config/octane.php`.
pub fn config_server(config: &str) -> Option<String> {
    let at = config.find("'server'").or_else(|| config.find("\"server\""))?;
    let rest = &config[at + 8..];
    let end = rest.find([',', '\n']).map_or(rest.len(), |i| {
        // `env('A', 'b')` holds a comma: read to the closing parenthesis.
        if rest[..i].contains('(') {
            rest.find(')').unwrap_or(i)
        } else {
            i
        }
    });
    let expr = &rest[..end];
    SERVERS.iter().find(|s| expr.contains(&format!("'{s}'")) || expr.contains(&format!("\"{s}\""))).map(|s| s.to_string())
}

/// `ext-*` entries of composer.json `require`, as extension names (`ext-pdo_mysql` -> `pdo_mysql`).
pub fn required_exts(project: &Path) -> Vec<String> {
    let Some(json) = composer(project) else { return Vec::new() };
    let Some(require) = json.get("require").and_then(Value::as_object) else { return Vec::new() };
    require.keys().filter_map(|k| k.strip_prefix("ext-")).map(|e| e.to_ascii_lowercase()).collect()
}

/// Required extensions the PHP does not load. Names compare case-insensitively, `-` as `_`
/// (`ext-zend-opcache` is `Zend OPcache`).
pub fn missing_exts(required: &[String], loaded: &[String]) -> Vec<String> {
    let norm = |s: &str| s.to_ascii_lowercase().replace(['-', ' '], "_");
    let have: Vec<String> = loaded.iter().map(|l| norm(l)).collect();
    required.iter().filter(|r| !have.contains(&norm(r))).cloned().collect()
}

/// Can Octane's Swoole/OpenSwoole server run with this PHP? `modules` is `php -m` of it.
pub fn swoole_support(windows: bool, modules: &[String]) -> Result<(), String> {
    if windows {
        return Err(String::from(
            "Swoole and OpenSwoole are not available on Windows: they support Linux and macOS only (on Windows through WSL or Cygwin). Use FrankenPHP or RoadRunner here.",
        ));
    }
    if modules.iter().any(|m| m.eq_ignore_ascii_case("swoole") || m.eq_ignore_ascii_case("openswoole")) {
        return Ok(());
    }
    Err(String::from(
        "This PHP has no swoole/openswoole extension, and glint's static PHP builds cannot load PECL extensions (no phpize or compiler). Use a PHP from your package manager with `pecl install swoole`, or FrankenPHP/RoadRunner.",
    ))
}

/// The commands that install Octane for `server`, run in the project folder.
pub fn install_commands(server: &str) -> Vec<String> {
    vec![
        String::from("composer require laravel/octane --no-interaction"),
        format!("php artisan octane:install --server={server} --no-interaction"),
    ]
}

/// The site-process command for a RoadRunner/Swoole site (a proxy site forwards to its port).
pub fn start_command(server: &str, port: u16) -> String {
    format!("php artisan octane:start --server={server} --host=127.0.0.1 --port={port}")
}

/// Commands running one after the other on a worker; every output line is kept for the panel.
pub struct Task {
    pub title: String,
    pub lines: Vec<String>,
    rx: Receiver<Line>,
    pub done: Option<bool>,
    /// The running command's pid (0 between commands) and the Cancel flag.
    pid: Arc<AtomicU32>,
    stop: Arc<AtomicBool>,
}

enum Line {
    Text(String),
    Done(bool),
}

impl Task {
    /// `prepare` builds each command (the site's PATH and env); a failing one ends the run.
    pub fn spawn(title: String, cwd: PathBuf, commands: Vec<String>, prepare: impl Fn(&str) -> std::process::Command + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel();
        let (pid, stop) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicBool::new(false)));
        let (pid_w, stop_w) = (pid.clone(), stop.clone());
        std::thread::spawn(move || {
            for line in commands {
                if stop_w.load(Ordering::Relaxed) {
                    break;
                }
                let _ = tx.send(Line::Text(format!("> {line}")));
                let mut cmd = prepare(&line);
                cmd.current_dir(&cwd).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
                let mut child = match super::platform::run_hidden(&mut cmd).spawn() {
                    Ok(child) => child,
                    Err(e) => {
                        let _ = tx.send(Line::Text(format!("Could not start: {e}")));
                        let _ = tx.send(Line::Done(false));
                        return;
                    }
                };
                pid_w.store(child.id(), Ordering::Relaxed);
                // Cancel may have come while it started: it saw no pid to kill.
                if stop_w.load(Ordering::Relaxed) {
                    super::platform::kill_tree(child.id(), true);
                }
                let readers: Vec<_> = [child.stdout.take().map(|s| Box::new(s) as Box<dyn std::io::Read + Send>), child.stderr.take().map(|s| Box::new(s) as Box<dyn std::io::Read + Send>)]
                    .into_iter()
                    .flatten()
                    .map(|stream| {
                        let tx = tx.clone();
                        std::thread::spawn(move || {
                            for line in BufReader::new(stream).lines().map_while(Result::ok) {
                                let _ = tx.send(Line::Text(line));
                            }
                        })
                    })
                    .collect();
                for r in readers {
                    let _ = r.join();
                }
                let ok = child.wait().is_ok_and(|s| s.success());
                pid_w.store(0, Ordering::Relaxed);
                if stop_w.load(Ordering::Relaxed) {
                    break;
                }
                if !ok {
                    let _ = tx.send(Line::Text(String::from("failed; the commands after it were not run")));
                    let _ = tx.send(Line::Done(false));
                    return;
                }
            }
            if stop_w.load(Ordering::Relaxed) {
                let _ = tx.send(Line::Text(String::from("cancelled")));
                let _ = tx.send(Line::Done(false));
            } else {
                let _ = tx.send(Line::Done(true));
            }
        });
        Self { title, lines: Vec::new(), rx, done: None, pid, stop }
    }

    /// Kills the running command with everything it started; the commands after it do not run.
    pub fn cancel(&self) {
        self.stop.store(true, Ordering::Relaxed);
        let pid = self.pid.load(Ordering::Relaxed);
        if pid != 0 {
            super::platform::kill_tree(pid, true);
        }
    }

    /// Takes the lines that arrived; true while it still runs.
    pub fn poll(&mut self) -> bool {
        while let Ok(line) = self.rx.try_recv() {
            match line {
                Line::Text(text) => self.lines.push(text),
                Line::Done(ok) => self.done = Some(ok),
            }
        }
        self.done.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn project(tag: &str, files: &[(&str, &str)]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("glint-octane-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for (name, text) in files {
            let path = dir.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        dir
    }

    #[test]
    fn octane_state() {
        let plain = project("plain", &[("composer.json", r#"{"require":{"laravel/framework":"^12"}}"#)]);
        assert_eq!(detect(&plain), State::Missing);
        assert_eq!(detect(&plain).label(), "Octane: not installed");
        let config = "<?php\nreturn [\n    'server' => env('OCTANE_SERVER', 'roadrunner'),\n    'https' => env('OCTANE_HTTPS', false),\n];\n";
        let rr = project("rr", &[("composer.json", r#"{"require":{"laravel/octane":"^2"}}"#), ("config/octane.php", config)]);
        assert_eq!(detect(&rr).label(), "Octane: installed (roadrunner)");
        let fp = project("fp", &[("composer.json", r#"{"require":{"laravel/octane":"^2"}}"#), ("config/octane.php", config), (".env", "APP_NAME=x\nOCTANE_SERVER=frankenphp\n")]);
        assert_eq!(detect(&fp).server(), Some("frankenphp"));
        let bare = project("bare", &[("composer.json", r#"{"require-dev":{"laravel/octane":"^2"}}"#)]);
        assert_eq!(detect(&bare), State::Installed(None));
        assert_eq!(config_server("'server' => 'swoole',"), Some(String::from("swoole")));
        for d in [plain, rr, fp, bare] {
            let _ = fs::remove_dir_all(d);
        }
    }

    #[test]
    fn composer_extension_check() {
        let p = project("ext", &[("composer.json", r#"{"require":{"php":"^8.2","ext-gd":"*","ext-intl":"*","ext-PDO_MySQL":"*","ext-redis":"*","ext-zend-opcache":"*"}}"#)]);
        let req = required_exts(&p);
        assert_eq!(req.len(), 5);
        let loaded: Vec<String> = ["Core", "PDO", "pdo_mysql", "gd", "Zend OPcache"].iter().map(|s| s.to_string()).collect();
        assert_eq!(missing_exts(&req, &loaded), ["intl", "redis"]);
        assert!(required_exts(Path::new("Z:/nope")).is_empty());
        let _ = fs::remove_dir_all(p);
    }

    /// Cancel kills the running command's tree; the next command never runs.
    #[test]
    fn cancel_stops_the_run() {
        let long = if cfg!(windows) { "ping -n 30 127.0.0.1 >NUL" } else { "sleep 30" };
        let mut task = Task::spawn(String::from("t"), std::env::temp_dir(), vec![long.to_string(), String::from("echo after")], |l| super::super::siteprocs::shell(l));
        let start = std::time::Instant::now();
        while task.lines.is_empty() {
            task.poll();
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
        task.cancel();
        while task.poll() {
            assert!(start.elapsed().as_secs() < 15, "still running");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_eq!(task.done, Some(false));
        assert_eq!(task.lines.last().map(String::as_str), Some("cancelled"));
        assert!(!task.lines.iter().any(|l| l.contains("after")), "{:?}", task.lines);
    }

    #[test]
    fn swoole_rules() {
        assert!(swoole_support(true, &[String::from("swoole")]).unwrap_err().contains("not available on Windows"));
        assert!(swoole_support(false, &[String::from("openswoole")]).is_ok());
        assert!(swoole_support(false, &[String::from("pdo")]).unwrap_err().contains("pecl install swoole"));
        assert_eq!(install_commands("frankenphp")[1], "php artisan octane:install --server=frankenphp --no-interaction");
        assert_eq!(start_command("roadrunner", 8000), "php artisan octane:start --server=roadrunner --host=127.0.0.1 --port=8000");
    }
}
