//! Xdebug per PHP version. Windows builds (windows.php.net) get the matching DLL from
//! xdebug.org in their `ext/` on the first switch-on; php.ini gets a block glint adds and
//! removes. The static Linux/macOS builds have no Xdebug and cannot load one.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use eframe::egui::{self, FontId, RichText, Ui};

use super::super::icons::Icon;
use super::super::theme::Palette;
use super::super::{badge, ghost_button};
use super::paths::Kind;
use super::platform::{self, run_hidden};
use super::{detail, phpini, EnvState};

const MARK: &str = "; Xdebug: switched on and off by glint (Environment > PHP > Xdebug)";
const SETTINGS: [(&str, &str); 3] = [("xdebug.mode", "debug"), ("xdebug.start_with_request", "trigger"), ("xdebug.client_port", "9003")];
const PAGES: [&str; 2] = ["https://xdebug.org/download", "https://xdebug.org/download/historical"];

pub const LAUNCH_JSON: &str = r#"{
    "version": "0.2.0",
    "configurations": [
        {
            "name": "Listen for Xdebug (glint)",
            "type": "php",
            "request": "launch",
            "port": 9003
        }
    ]
}
"#;

const PHPSTORM: &str = "PhpStorm: Settings > PHP > Debug, Xdebug port 9003, then \"Start Listening for PHP Debug Connections\". \
Xdebug starts only on a trigger: the Xdebug helper browser extension, ?XDEBUG_TRIGGER=1 in the URL, or XDEBUG_TRIGGER=1 in the environment of a CLI script.";

/// Why glint cannot switch Xdebug on for this install, if it cannot.
pub fn unsupported(php_dir: &Path) -> Option<&'static str> {
    (!cfg!(windows) || phpini::is_static(php_dir)).then_some(
        "Not available for this build: the static PHP glint installs here (static-php-cli) ships without Xdebug and cannot load zend_extension modules.",
    )
}

pub fn dll(php_dir: &Path) -> PathBuf {
    php_dir.join("ext").join("php_xdebug.dll")
}

/// A line glint owns: the marker, `zend_extension=...xdebug...`, or one of the three settings.
fn is_ours(line: &str) -> bool {
    let t = line.trim();
    if t == MARK {
        return true;
    }
    let Some((key, value)) = t.split_once('=').filter(|_| !t.starts_with(';')) else { return false };
    let key = key.trim();
    (key == "zend_extension" && value.to_ascii_lowercase().contains("xdebug")) || SETTINGS.iter().any(|(k, _)| *k == key)
}

/// Is Xdebug loaded by this php.ini (an active `zend_extension` line)?
pub fn enabled(ini: &str) -> bool {
    ini.lines().any(|l| is_ours(l) && l.trim_start().starts_with("zend_extension"))
}

/// php.ini (`\n` endings) with glint's Xdebug block removed, then appended again when `on`.
pub fn set_ini(text: &str, on: bool) -> String {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut out = String::with_capacity(text.len() + 200);
    for (i, line) in lines.iter().enumerate() {
        let our_header = line.trim() == "[xdebug]" && lines.get(i + 1).is_some_and(|n| n.trim() == MARK);
        if !our_header && !is_ours(line) {
            out.push_str(line);
        }
    }
    if on {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        // Its own section: a block after a [PATH=] or [HOST=] section would only apply there.
        out.push_str(&format!("[xdebug]\n{MARK}\nzend_extension=xdebug\n"));
        for (key, value) in SETTINGS {
            out.push_str(&format!("{key} = {value}\n"));
        }
    }
    out
}

#[derive(Debug, PartialEq)]
pub struct Build {
    /// "8.3"
    pub minor: String,
    pub ts: bool,
    /// Visual Studio major version: 15 (VC15), 16 (VS16), 17 (VS17).
    pub vs: u8,
    pub x64: bool,
}

/// From `php -v`'s first line: `PHP 8.3.37 (cli) (built: ...) (NTS Visual C++ 2019 x64)`.
pub fn build_from(v: &str) -> Option<Build> {
    let first = v.lines().next()?;
    let ver = first.strip_prefix("PHP ")?.split_whitespace().next()?;
    let minor = ver.split('.').take(2).collect::<Vec<_>>().join(".");
    let vs = [("2017", 15), ("2019", 16), ("2022", 17)]
        .into_iter()
        .find(|(year, _)| first.contains(&format!("Visual C++ {year}")))?
        .1;
    Some(Build { minor, ts: first.contains("(ZTS"), vs, x64: first.contains(" x64)") })
}

#[derive(Debug, PartialEq)]
pub struct Dll {
    pub url: String,
    pub sha256: String,
    pub version: String,
}

/// The newest stable DLL for `b` on an xdebug.org download page. Entries look like
/// `title="SHA256:&nbsp;<hex>" href='/files/php_xdebug-3.5.3-8.3-nts-vs16-x86_64.dll'`; old
/// releases name it `php_xdebug-3.1.6-7.4-vc15-nts-x86_64.dll` (thread safe: no `nts`).
pub fn pick(html: &str, b: &Build) -> Option<Dll> {
    html.split("SHA256:&nbsp;").skip(1).find_map(|chunk| {
        let sha: String = chunk.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
        let href = chunk.split("href='").nth(1)?.split('\'').next()?;
        let mut parts = href.strip_prefix("/files/php_xdebug-")?.strip_suffix(".dll")?.split('-');
        let version = parts.next()?;
        let rest: Vec<&str> = parts.collect();
        let has = |token: String| rest.contains(&token.as_str());
        let ok = sha.len() == 64
            && version.chars().all(|c| c.is_ascii_digit() || c == '.')
            && rest.first() == Some(&b.minor.as_str())
            && (has(format!("vs{}", b.vs)) || has(format!("vc{}", b.vs)))
            && has(String::from("nts")) != b.ts
            && has(String::from("x86_64")) == b.x64;
        ok.then(|| Dll { url: format!("https://xdebug.org{href}"), sha256: sha, version: version.to_string() })
    })
}

fn php(php_dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = run_hidden(Command::new(php_dir.join(platform::exe("php"))).args(args).current_dir(php_dir))
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Could not run php: {e}"))?;
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// "Xdebug v3.5.3" from `php -v` with this install's php.ini, or None when it is not loaded.
pub fn loaded(php_dir: &Path) -> Option<String> {
    let ini = php_dir.join("php.ini");
    let text = php(php_dir, &["-c", &ini.to_string_lossy(), "-v"]).ok()?;
    loaded_from(&text)
}

pub fn loaded_from(php_v: &str) -> Option<String> {
    let at = php_v.find("with Xdebug v")?;
    php_v[at + 5..].split([',', '\n', '\r']).next().map(|s| s.trim().to_string())
}

/// Downloads the matching DLL into `ext/php_xdebug.dll` (sha256 from xdebug.org checked).
/// Blocking; returns the Xdebug version.
pub fn download(php_dir: &Path) -> Result<String, String> {
    let v = php(php_dir, &["-n", "-v"])?;
    let b = build_from(&v).ok_or_else(|| format!("Unknown PHP build: {}", v.lines().next().unwrap_or("no output from php -v")))?;
    let mut found = None;
    for page in PAGES {
        let out = run_hidden(Command::new("curl").args(["-fsSL", "--max-time", "60", "-A", "glint", page]))
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("Could not run curl: {e}"))?;
        if !out.status.success() {
            return Err(format!("Could not read {page} ({})", out.status));
        }
        found = pick(&String::from_utf8_lossy(&out.stdout), &b);
        if found.is_some() {
            break;
        }
    }
    let ts = if b.ts { "TS" } else { "NTS" };
    let arch = if b.x64 { "x64" } else { "x86" };
    let dll_info = found.ok_or_else(|| format!("xdebug.org has no Xdebug DLL for PHP {} {ts} VS{} {arch}", b.minor, b.vs))?;
    let dest = dll(php_dir);
    let part = dest.with_extension("dll.partial");
    let status = run_hidden(Command::new("curl").args(["-fsSL", "--max-time", "300", "-A", "glint", "-o"]).arg(&part).arg(&dll_info.url))
        .stdin(Stdio::null())
        .status()
        .map_err(|e| format!("Could not run curl: {e}"))?;
    if !status.success() {
        let _ = fs::remove_file(&part);
        return Err(format!("Download failed ({status}): {}", dll_info.url));
    }
    let actual = platform::sha256(&part)?;
    if !actual.eq_ignore_ascii_case(&dll_info.sha256) {
        let _ = fs::remove_file(&part);
        return Err(format!("SHA256 mismatch for {}: expected {}, got {actual}", dll_info.url, dll_info.sha256));
    }
    fs::rename(&part, &dest).map_err(|e| format!("Could not place {}: {e}", dest.display()))?;
    Ok(dll_info.version)
}

/// The Xdebug page of one PHP version in its detail view.
#[derive(Default)]
pub(super) struct Panel {
    job: Option<Receiver<Result<String, String>>>,
    /// `php -v`'s Xdebug line; read when the page opens and after each switch.
    loaded: Option<Option<String>>,
    notice: Option<(bool, String)>,
}

impl EnvState {
    /// Writes or removes the Xdebug block in PHP `ver`'s php.ini, then restarts its running pools.
    pub(super) fn set_xdebug(&mut self, ver: &str, on: bool) -> Result<String, String> {
        let ini = self.paths.app_dir(Kind::Php, ver).join("php.ini");
        let (text, crlf) = detail::load_text(&ini)?;
        detail::save_text(&ini, &set_ini(&text, on), crlf)?;
        let state = if on { "on" } else { "off" };
        if !self.version_running(Kind::Php, ver) {
            return Ok(format!("Xdebug {state}; it applies when PHP {ver} starts"));
        }
        self.stop_engine(Kind::Php, ver);
        self.start_web()?;
        self.restart.retain(|v| v != ver);
        Ok(format!("Xdebug {state}; PHP {ver} pools restarted"))
    }

    pub(super) fn xdebug_panel(&mut self, ui: &mut Ui, p: &Palette, ver: &str, x: &mut Panel) {
        let dir = self.paths.app_dir(Kind::Php, ver);
        if let Some(why) = unsupported(&dir) {
            ui.label(RichText::new(why).color(p.muted).size(11.0));
            return;
        }
        if let Some(rx) = &x.job {
            match rx.try_recv() {
                Err(TryRecvError::Empty) => ui.ctx().request_repaint_after(std::time::Duration::from_millis(200)),
                Ok(Ok(version)) => {
                    x.job = None;
                    x.notice = Some(match self.set_xdebug(ver, true) {
                        Ok(text) => (true, format!("Xdebug {version} downloaded. {text}")),
                        Err(e) => (false, e),
                    });
                    x.loaded = None;
                }
                Ok(Err(e)) => {
                    x.job = None;
                    x.notice = Some((false, e));
                }
                Err(TryRecvError::Disconnected) => x.job = None,
            }
        }
        let on = fs::read_to_string(dir.join("php.ini")).is_ok_and(|t| enabled(&t));
        let loaded = x.loaded.get_or_insert_with(|| loaded(&dir)).clone();
        let mut want = on;
        ui.horizontal(|ui| {
            ui.add_enabled(x.job.is_none(), egui::Checkbox::new(&mut want, "Xdebug"));
            badge(ui, if on { "On" } else { "Off" }, if on { p.success_fill } else { p.idle_fill }, p);
            if x.job.is_some() {
                ui.spinner();
                ui.label(RichText::new("downloading Xdebug from xdebug.org…").color(p.muted).size(11.0));
            }
        });
        let status = match &loaded {
            Some(v) => format!("php -v: with {v}"),
            None => String::from("php -v: Xdebug not loaded"),
        };
        ui.label(RichText::new(status).color(p.muted).size(11.0));
        ui.label(RichText::new("Off by default: Xdebug slows every request. On writes zend_extension=xdebug, xdebug.mode = debug, xdebug.start_with_request = trigger and xdebug.client_port = 9003 to php.ini.").color(p.faint).size(10.5));
        if want != on {
            if want && !dll(&dir).is_file() {
                let (tx, rx) = mpsc::channel();
                let d = dir.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(download(&d));
                });
                x.job = Some(rx);
                x.notice = None;
            } else {
                x.notice = Some(match self.set_xdebug(ver, want) {
                    Ok(text) => (true, text),
                    Err(e) => (false, e),
                });
                x.loaded = None;
            }
        }
        if let Some((ok, text)) = &x.notice {
            ui.label(RichText::new(text).color(if *ok { p.success } else { p.danger }).size(11.0));
        }
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("VS Code (PHP Debug extension)").color(p.text).size(11.5));
            if ghost_button(ui, "Copy VS Code launch.json", Icon::Copy, p).clicked() {
                ui.ctx().copy_text(LAUNCH_JSON.to_string());
            }
        });
        let mut view = LAUNCH_JSON;
        ui.add(egui::TextEdit::multiline(&mut view).font(FontId::monospace(11.0)).desired_width(f32::INFINITY).desired_rows(11));
        ui.add_space(8.0);
        ui.label(RichText::new(PHPSTORM).color(p.muted).size(11.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ini_block_round_trip() {
        let base = "[PHP]\nmemory_limit = 512M\n;zend_extension=opcache\n";
        let on = set_ini(base, true);
        assert!(enabled(&on), "{on}");
        assert!(on.ends_with("[xdebug]\n; Xdebug: switched on and off by glint (Environment > PHP > Xdebug)\nzend_extension=xdebug\nxdebug.mode = debug\nxdebug.start_with_request = trigger\nxdebug.client_port = 9003\n"), "{on}");
        assert_eq!(set_ini(&on, true), on, "switching on twice adds one block");
        assert_eq!(set_ini(&on, false), base);
        assert!(!enabled(base));
        // A hand-written line is replaced by glint's block, a commented one is left alone.
        let manual = "zend_extension=\"C:\\php\\ext\\php_xdebug.dll\"\n;xdebug.mode=profile\n";
        assert!(enabled(manual));
        assert_eq!(set_ini(manual, false), ";xdebug.mode=profile\n");
        assert_eq!(set_ini("a = 1", false), "a = 1");
    }

    #[test]
    fn build_and_pick() {
        let b = build_from("PHP 8.3.37 (cli) (built: Nov 18 2026 10:11:12) (NTS Visual C++ 2019 x64)\nCopyright (c) The PHP Group\n").unwrap();
        assert_eq!(b, Build { minor: String::from("8.3"), ts: false, vs: 16, x64: true });
        assert!(build_from("PHP 8.4.15 (cli) (built: x) (ZTS Visual C++ 2022 x64)").unwrap().ts);
        assert!(build_from("PHP 8.3.0 (cli) (built: x) (NTS)").is_none(), "static builds name no compiler");
        // Lines as they appear on xdebug.org/download and /download/historical (2026-12).
        let html = "<a title=\"SHA256:&nbsp;6e50b5d00bdf9595759b7cc781dc9e2c39cb34fd5b2a7de83e476824a88657df\" href='/files/php_xdebug-3.6.0alpha1-8.3-nts-vs16-x86_64.dll'>x</a>\
            <a title=\"SHA256:&nbsp;c178f05068a6f0cef4a37eaca6003a56120004bf4ac20db6ff20f6f1ce0b439e\" href='/files/php_xdebug-3.5.3-8.3-ts-vs16-x86_64.dll'>x</a>\
            <a title=\"SHA256:&nbsp;4c80487592484c36d21a7006a53738dfc07884fc6867720ddc5c11559371cdce\" href='/files/php_xdebug-3.5.3-8.3-nts-vs16-x86_64.dll'>x</a>\
            <a title=\"SHA256:&nbsp;704a27985094e71803ab5dd2e75099d860d9fdb1de623013f567219c3d780721\" href='/files/php_xdebug-3.1.6-7.4-vc15-nts-x86_64.dll'>x</a>\
            <a title=\"SHA256:&nbsp;a3ffd4d5b1f9ca0766b1f3ed321246808a51ce4ba49dc32ae195bfafc4d4d9a2\" href='/files/php_xdebug-3.1.6-7.4-vc15-x86_64.dll'>x</a>";
        let dll = pick(html, &b).unwrap();
        assert_eq!(dll.url, "https://xdebug.org/files/php_xdebug-3.5.3-8.3-nts-vs16-x86_64.dll");
        assert_eq!(dll.sha256, "4c80487592484c36d21a7006a53738dfc07884fc6867720ddc5c11559371cdce");
        assert_eq!(dll.version, "3.5.3");
        let old = Build { minor: String::from("7.4"), ts: false, vs: 15, x64: true };
        assert!(pick(html, &old).unwrap().url.ends_with("php_xdebug-3.1.6-7.4-vc15-nts-x86_64.dll"));
        let old_ts = Build { ts: true, ..old };
        assert!(pick(html, &old_ts).unwrap().url.ends_with("php_xdebug-3.1.6-7.4-vc15-x86_64.dll"));
        assert!(pick(html, &Build { minor: String::from("8.4"), ts: false, vs: 17, x64: true }).is_none());
        assert_eq!(
            loaded_from("PHP 8.3.37 (cli)\n    with Zend OPcache v8.3.37, Copyright (c), by Zend Technologies\n    with Xdebug v3.5.3, Copyright (c) 2002-2026, by Derick Rethans\n").as_deref(),
            Some("Xdebug v3.5.3")
        );
        assert_eq!(loaded_from("PHP 8.3.37 (cli)\n"), None);
    }

    /// One FastCGI GET of `script` straight to a pool; the page's stdout.
    fn fastcgi(port: u16, script: &Path, query: &str) -> String {
        use std::io::{Read, Write};
        let record = |kind: u8, body: &[u8]| -> Vec<u8> {
            let mut r = vec![1, kind, 0, 1, (body.len() >> 8) as u8, body.len() as u8, 0, 0];
            r.extend_from_slice(body);
            r
        };
        let script = script.to_string_lossy().into_owned();
        let mut params = Vec::new();
        for (k, v) in [
            ("SCRIPT_FILENAME", script.as_str()),
            ("SCRIPT_NAME", "/index.php"),
            ("REQUEST_URI", "/index.php"),
            ("REQUEST_METHOD", "GET"),
            ("QUERY_STRING", query),
            ("SERVER_NAME", "xdebug.test"),
            ("SERVER_PROTOCOL", "HTTP/1.1"),
            ("GATEWAY_INTERFACE", "CGI/1.1"),
            ("REMOTE_ADDR", "127.0.0.1"),
        ] {
            assert!(k.len() < 128 && v.len() < 128);
            params.extend_from_slice(&[k.len() as u8, v.len() as u8]);
            params.extend_from_slice(k.as_bytes());
            params.extend_from_slice(v.as_bytes());
        }
        let mut out = record(1, &[0, 1, 0, 0, 0, 0, 0, 0]);
        out.extend(record(4, &params));
        out.extend(record(4, &[]));
        out.extend(record(5, &[]));
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(std::time::Duration::from_secs(30))).unwrap();
        s.write_all(&out).unwrap();
        let mut buf = Vec::new();
        let _ = s.read_to_end(&mut buf);
        let (mut at, mut stdout) = (0, Vec::new());
        while at + 8 <= buf.len() {
            let len = ((buf[at + 4] as usize) << 8) | buf[at + 5] as usize;
            let end = (at + 8 + len).min(buf.len());
            if buf[at + 1] == 6 {
                stdout.extend_from_slice(&buf[at + 8..end]);
            }
            at = end + buf[at + 6] as usize;
        }
        let text = String::from_utf8_lossy(&stdout).into_owned();
        text.split("\r\n\r\n").nth(1).unwrap_or(&text).to_string()
    }

    /// Real run in `%TEMP%\glint-xdebug` (APPDATA/LOCALAPPDATA there too): installs PHP 8.3,
    /// switches Xdebug on (download from xdebug.org), sees "with Xdebug" in `php -v`, sends a
    /// request with XDEBUG_TRIGGER to the running pool and receives the DBGp init packet on
    /// 127.0.0.1:9003, then switches it off again.
    #[test]
    #[ignore]
    fn real_xdebug() {
        use super::super::super::config::Settings;
        use super::super::scratch;
        use super::super::sites::{Site, Web};
        use std::io::Read;
        use std::time::Duration;
        let temp = std::env::temp_dir();
        let temp = fs::canonicalize(&temp).ok().map(|p| PathBuf::from(p.to_string_lossy().trim_start_matches(r"\\?\"))).unwrap_or(temp);
        let root = temp.join("glint-xdebug");
        let config = root.join("config");
        fs::create_dir_all(&config).unwrap();
        for var in ["APPDATA", "LOCALAPPDATA", "XDG_CONFIG_HOME", "XDG_DATA_HOME"] {
            std::env::set_var(var, &config);
        }
        let mut settings = Settings::default();
        settings.env_root = root.join("data").display().to_string();
        settings.env_autostart = false;
        settings.set_port("php_port_base", 33300);
        let mut env = EnvState::load(&settings);
        assert!(env.paths.root.starts_with(&root));
        if env.active(Kind::Php).is_none() {
            env.install_latest(Kind::Php).unwrap();
            scratch::wait(&mut env, "PHP install", 900, |e| e.job.is_none());
            assert!(env.last_error.is_none(), "{:?}", env.last_error);
        }
        let ver = env.active(Kind::Php).unwrap();
        let dir = env.paths.app_dir(Kind::Php, &ver);
        println!("PHP {ver} in {}", dir.display());
        if let Some(why) = unsupported(&dir) {
            println!("{why}");
            return;
        }
        let site = root.join("site");
        fs::create_dir_all(&site).unwrap();
        let index = site.join("index.php");
        fs::write(&index, "<?php echo 'xdebug=', extension_loaded('xdebug') ? phpversion('xdebug') : 'off';").unwrap();
        env.sites = vec![Site { host: String::from("xdebug.test"), root: site, php: ver.clone(), ssl: false, web: Web::Apache, proxy: None, worker: false }];
        // Pools only: no web server is installed in this root.
        for web in ["apache", "nginx", "frankenphp"] {
            env.uses.insert(web, false);
        }
        let _ = env.set_xdebug(&ver, false);
        env.start_web().unwrap();
        let port = env.php_ports(&ver)[0];
        println!("before: {}", fastcgi(port, &index, "XDEBUG_TRIGGER=1"));

        // On: what the switch does on a first click (download), then php.ini + pool restart.
        let _ = fs::remove_file(dll(&dir));
        let version = download(&dir).unwrap();
        println!("downloaded Xdebug {version}: {} ({} bytes)", dll(&dir).display(), fs::metadata(dll(&dir)).unwrap().len());
        println!("switch on: {}", env.set_xdebug(&ver, true).unwrap());
        let v = php(&dir, &["-c", &dir.join("php.ini").to_string_lossy(), "-v"]).unwrap();
        for line in v.lines() {
            println!("php -v | {line}");
        }
        assert!(v.contains("with Xdebug v"), "{v}");

        let listener = std::net::TcpListener::bind(("127.0.0.1", 9003)).expect("127.0.0.1:9003 is busy (an IDE listening?)");
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            if let Ok((mut c, _)) = listener.accept() {
                c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                let (mut buf, mut chunk) = (Vec::new(), [0u8; 4096]);
                while buf.iter().filter(|b| **b == 0).count() < 2 {
                    match c.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                }
                let _ = tx.send(String::from_utf8_lossy(&buf).replace('\0', " | "));
            }
        });
        let plain = fastcgi(port, &index, "");
        println!("no trigger: {plain}");
        assert!(rx.recv_timeout(Duration::from_millis(500)).is_err(), "no trigger, no debug session");
        let page = fastcgi(port, &index, "XDEBUG_TRIGGER=1");
        println!("with trigger: {page}");
        let init = rx.recv_timeout(Duration::from_secs(10)).expect("no DBGp connection on 9003");
        println!("DBGp: {init}");
        assert!(page.starts_with("xdebug=3."), "{page}");
        assert!(init.contains("<init ") && init.contains("index.php"), "{init}");

        // The panel lays out headlessly with this state.
        let ctx = egui::Context::default();
        super::super::super::theme::install_fonts(&ctx);
        let p = Palette::from_settings(&settings);
        let mut panel = Panel::default();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| env.xdebug_panel(ui, &p, &ver, &mut panel));
        out.textures_delta.clear();
        let texts: Vec<String> = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            })
            .collect();
        println!("panel: {}", texts.iter().filter(|t| t.starts_with("php -v") || t.starts_with("Copy") || *t == "On").cloned().collect::<Vec<_>>().join(" / "));
        assert!(texts.iter().any(|t| t.starts_with("php -v: with Xdebug v")), "{texts:?}");

        println!("switch off: {}", env.set_xdebug(&ver, false).unwrap());
        let v = php(&dir, &["-c", &dir.join("php.ini").to_string_lossy(), "-v"]).unwrap();
        println!("php -v after off has Xdebug: {}", v.contains("Xdebug"));
        let off = fastcgi(port, &index, "XDEBUG_TRIGGER=1");
        println!("after off: {off}");
        env.stop_stack();
        assert!(!v.contains("Xdebug") && off == "xdebug=off", "{v} {off}");
    }
}
