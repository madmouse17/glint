//! Real tests of the wave A features run in a throwaway env root: engines come from the
//! archives already in the user's download folder (read only), installed through glint's own
//! install-from-file path. `APPDATA`/`XDG_CONFIG_HOME` point at the scratch root too, so
//! `sites.tsv` and the database shutdown files of the user are never read or written.

use std::path::PathBuf;
use std::time::Duration;

use eframe::egui;

use super::super::config::Settings;
use super::paths::Kind;
use super::{catalog, EnvState};

/// `%TEMP%\glint-wave-a\<tag>`, kept between runs so engines are extracted once.
/// The long spelling: nginx for Windows cannot open its config under an 8.3 short name
/// (`C:\Users\MOBILE~1\...`), which `%TEMP%` often is.
pub fn root(tag: &str) -> PathBuf {
    let temp = std::env::temp_dir();
    let long = std::fs::canonicalize(&temp).ok().map(|p| PathBuf::from(p.to_string_lossy().trim_start_matches(r"\\?\"))).unwrap_or(temp);
    long.join("glint-wave-a").join(tag)
}

/// The user's real download cache, read only.
fn downloads() -> PathBuf {
    super::platform::default_data_root().join("downloads")
}

/// An EnvState on a scratch root with `ports` set, and `kinds` installed from local archives.
pub fn env(tag: &str, ports: &[(&str, u16)], kinds: &[Kind]) -> (EnvState, Settings) {
    let root = root(tag);
    let config = root.join("config");
    std::fs::create_dir_all(&config).unwrap();
    std::env::set_var("APPDATA", &config);
    std::env::set_var("XDG_CONFIG_HOME", &config);
    let mut settings = Settings::default();
    settings.env_root = root.join("data").display().to_string();
    settings.env_autostart = false;
    for (key, port) in ports {
        settings.set_port(key, *port);
    }
    let mut env = EnvState::load(&settings);
    assert!(env.paths.root.starts_with(&root), "scratch root: {}", env.paths.root.display());
    let archives: Vec<PathBuf> = std::fs::read_dir(downloads()).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    for &kind in kinds {
        if env.active(kind).is_some() {
            continue;
        }
        let archive = archives
            .iter()
            .find(|p| p.file_name().and_then(|n| n.to_str()).and_then(catalog::guess_file).is_some_and(|(k, _)| k == kind));
        match archive {
            Some(archive) => {
                println!("installing {} from {}", kind.label(), archive.display());
                env.install_local(archive.clone());
            }
            // An empty download cache: fetch the newest release into the scratch root.
            None => {
                println!("downloading {} (no archive in {})", kind.label(), downloads().display());
                env.install_latest(kind).unwrap();
            }
        }
        wait(&mut env, kind.label(), 900, |e| e.job.is_none());
        assert!(env.last_error.is_none(), "{:?}", env.last_error);
        assert!(env.active(kind).is_some(), "{} installed", kind.label());
    }
    (env, settings)
}

/// Ticks the state until `done` or panics after `secs`.
pub fn wait(env: &mut EnvState, what: &str, secs: u64, done: impl Fn(&EnvState) -> bool) {
    let ctx = egui::Context::default();
    let deadline = std::time::Instant::now() + Duration::from_secs(secs);
    while !done(env) {
        assert!(std::time::Instant::now() < deadline, "timeout: {what}");
        env.tick(&ctx);
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// HTTP status of `url` with `host` resolved to 127.0.0.1.
pub fn status(host: &str, port: u16, path: &str) -> String {
    let out = std::process::Command::new("curl")
        .args(["-s", "-o", if cfg!(windows) { "NUL" } else { "/dev/null" }, "-w", "%{http_code}", "--resolve"])
        .arg(format!("{host}:{port}:127.0.0.1"))
        .arg(format!("http://{host}:{port}{path}"))
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// Every wave A view laid out headlessly with real data (scratch root "db", MySQL running):
/// Doctor with results, Logs with a parsed Laravel file and an open trace, Sites with the
/// framework pill and site processes, MySQL detail with the database list. Fails on panics
/// and on egui's "ID clash" warnings.
#[test]
#[ignore]
fn real_wave_a_pages_lay_out() {
    use super::super::theme::Palette;
    use super::sites::{Site, Web};
    use std::fs;
    let ports = [("mysql_port", 13406), ("apache_http", 18481), ("apache_https", 18843), ("php_port_base", 33000)];
    let (mut env, mut settings) = env("db", &ports, &[Kind::Mysql, Kind::Php, Kind::Apache]);
    let ctx = egui::Context::default();
    super::super::theme::install_fonts(&ctx);
    super::super::theme::apply(&ctx, &settings);
    let p = Palette::from_settings(&settings);
    let app = root("db").join("ci3 app");
    for (file, text) in [
        ("index.php", "<?php echo 1;"),
        ("system/core/CodeIgniter.php", "<?php"),
        ("application/logs/log-2026-12-01.php", "<?php defined('BASEPATH') OR exit('No direct script access allowed'); ?>\n\nERROR - 2026-12-01 10:00:00 --> Query error: x\nFROM y\n"),
        ("storage/logs/laravel.log", "[2026-12-01 10:00:05] local.ERROR: boom\n[stacktrace]\n#0 {main}\n"),
    ] {
        let path = app.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let php = env.active(Kind::Php).unwrap();
    env.sites = vec![Site { host: String::from("ci3.test"), root: app.clone(), php, ssl: false, web: Web::Apache, proxy: None, worker: false }];
    env.site_procs.defs = vec![super::siteprocs::ProcDef { host: String::from("ci3.test"), command: String::from("php -v"), with_site: false }];
    let mysql = env.active(Kind::Mysql).unwrap();
    env.start_sql(Kind::Mysql, &mysql).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while !super::super::services::port_open(13406) {
        assert!(std::time::Instant::now() < deadline, "mysql port");
        std::thread::sleep(Duration::from_millis(200));
    }
    let _ = std::process::Command::new(env.paths.app_dir(Kind::Mysql, &mysql).join("bin").join("mysql"))
        .env("MYSQL_PWD", "glint root pw")
        .args(["--no-defaults", "-uroot", "-h127.0.0.1", "-P13406", "-e", "CREATE DATABASE IF NOT EXISTS shown_db"])
        .status();
    env.dbtools.pws.insert(super::svc::svc_key(Kind::Mysql, &mysql), String::from("glint root pw"));
    let texts = |out: &egui::FullOutput| {
        out.shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    let frame = |env: &mut EnvState, settings: &mut Settings, page: &str| -> (usize, String) {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                env.instance_banner(ui, &p);
                match page {
                    "doctor" => env.show_doctor(ui, &p),
                    "logs" => env.show_logs(ui, &p),
                    "sites" => env.show_sites(ui, &p),
                    _ => env.show_environment(ui, &p, settings),
                }
            });
        });
        out.textures_delta.clear();
        (out.shapes.len(), texts(&out))
    };
    let mut report = Vec::new();
    // Doctor: frames until the worker answers.
    let t = std::time::Instant::now();
    loop {
        let r = frame(&mut env, &mut settings, "doctor");
        if !env.doctor.checks.is_empty() || t.elapsed() > Duration::from_secs(60) {
            report.push(("doctor", r, env.doctor.checks.len()));
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    assert!(!env.doctor.checks.is_empty());
    // Sites: the site form with the framework pill, and the site process card.
    env.begin_add_site();
    if let Some(form) = env.form.as_mut() {
        form.root = app.display().to_string();
    }
    let r = frame(&mut env, &mut settings, "sites");
    let detected = env.form.as_ref().and_then(|f| f.fw.detected).map(|f| f.label());
    report.push(("sites", r, usize::from(detected == Some("CodeIgniter 3"))));
    assert_eq!(detected, Some("CodeIgniter 3"));
    env.form = None;
    // Logs: select the site, open the first trace.
    frame(&mut env, &mut settings, "logs");
    let sources = super::logview::site_sources(&app);
    assert_eq!(sources.len(), 2, "{sources:?}");
    env.logs_view.select_file(sources[0].clone());
    let r = frame(&mut env, &mut settings, "logs");
    report.push(("logs", r, sources.len()));
    // MySQL detail with the Databases card (list read on a worker).
    env.detail = Some(super::detail::Detail::new(Kind::Mysql, mysql.clone(), &env.paths, &[]));
    let t = std::time::Instant::now();
    loop {
        let r = frame(&mut env, &mut settings, "env");
        if (env.dbtools.list_rx.is_none() && t.elapsed() > Duration::from_millis(500)) || t.elapsed() > Duration::from_secs(20) {
            report.push(("mysql detail", r, env.dbtools.dbs.len()));
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let want = [("doctor", "Re-run"), ("sites", "CodeIgniter 3"), ("sites", "Site processes"), ("logs", "boom"), ("logs", "#0 {main}"), ("mysql detail", "shown_db")];
    for (page, (shapes, text), extra) in &report {
        let clashes = text.lines().filter(|t| t.contains("ID clash") || t.contains("Double use")).count();
        println!("{page}: {shapes} shapes, {clashes} ID clashes, {extra}");
        assert_eq!(clashes, 0, "{page}");
        for (_, needle) in want.iter().filter(|(p, _)| p == page) {
            assert!(text.contains(needle), "{page} lacks {needle}: {text}");
        }
    }
    env.stop_engine(Kind::Mysql, &mysql);
}

/// `curl` output for `url` with its host resolved to 127.0.0.1; `-k` because the scratch mkcert
/// CA is not trusted. Extra args go before the URL.
fn curl(host: &str, port: u16, url: &str, extra: &[&str]) -> String {
    let out = std::process::Command::new("curl")
        .args(["-s", "-k", "--max-time", "5", "--resolve"])
        .arg(format!("{host}:{port}:127.0.0.1"))
        .args(extra)
        .arg(url)
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).to_string()
}

/// Proxy sites on the real Apache and Nginx of a scratch root, forwarding to a Node HTTP +
/// WebSocket server in %TEMP%: HTTP and HTTPS bodies come from the upstream with the site's
/// Host (or the target's, when rewritten) and X-Forwarded-*, a WebSocket handshake answers
/// 101 through the proxy, and a stopped upstream is seen as down.
#[test]
#[ignore]
fn real_proxy_sites() {
    use super::sites::{reachable, Proxy, Site, Web};
    use std::fs;
    let (a_http, a_https, n_http, n_https, up) = (18681, 18943, 18682, 18944, 18690);
    let ports = [("apache_http", a_http), ("apache_https", a_https), ("nginx_http", n_http), ("nginx_https", n_https), ("php_port_base", 34000)];
    let (mut env, _) = env("proxy", &ports, &[Kind::Apache, Kind::Nginx, Kind::Mkcert]);
    let dir = std::env::temp_dir().join("glint-proxy-upstream");
    fs::create_dir_all(&dir).unwrap();
    let script = dir.join("server.js");
    fs::write(
        &script,
        r#"const http = require('http'), crypto = require('crypto');
const server = http.createServer((req, res) => {
  const h = req.headers;
  res.setHeader('content-type', 'text/plain');
  res.end(`upstream ok path=${req.url} host=${h.host} proto=${h['x-forwarded-proto'] || ''} fhost=${h['x-forwarded-host'] || ''} ffor=${h['x-forwarded-for'] || ''}\n`);
});
server.on('upgrade', (req, socket) => {
  socket.on('error', () => {});
  const accept = crypto.createHash('sha1').update(req.headers['sec-websocket-key'] + '258EAFA5-E914-47DA-95CA-C5AB0DC85B11').digest('base64');
  socket.write('HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ' + accept + '\r\n\r\n');
  const msg = Buffer.from('ws ok host=' + req.headers.host);
  socket.write(Buffer.concat([Buffer.from([0x81, msg.length]), msg]));
});
server.listen(Number(process.argv[2]), '127.0.0.1');
"#,
    )
    .unwrap();
    let mut node = std::process::Command::new("node").arg(&script).arg(up.to_string()).spawn().expect("node on PATH");
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !super::super::services::port_open(up) {
        assert!(std::time::Instant::now() < deadline, "upstream did not listen");
        std::thread::sleep(Duration::from_millis(100));
    }
    let site = |host: &str, web: Web, target: &str, rewrite_host: bool| Site {
        host: host.to_string(),
        root: PathBuf::new(),
        php: String::new(),
        ssl: true,
        web,
        proxy: Some(Proxy { target: target.to_string(), rewrite_host }),
        worker: false,
    };
    // `localhost` targets ([::1] first on Windows, the upstream is on 127.0.0.1 only) and a
    // rewritten Host on each server.
    let local = super::sites::normalize_target(&up.to_string()).unwrap();
    let raw = format!("http://127.0.0.1:{up}");
    env.sites = vec![
        site("vite-a.test", Web::Apache, &local, false),
        site("vite-n.test", Web::Nginx, &local, false),
        site("raw-a.test", Web::Apache, &raw, true),
        site("raw-n.test", Web::Nginx, &raw, true),
    ];
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.start_web().unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while ![a_http, a_https, n_http, n_https].into_iter().all(super::super::services::port_open) {
            assert!(std::time::Instant::now() < deadline, "web ports did not open");
            std::thread::sleep(Duration::from_millis(200));
        }
        let mut failures = Vec::new();
        for (host, http, https, server) in [
            ("vite-a.test", a_http, a_https, "Apache"),
            ("vite-n.test", n_http, n_https, "Nginx"),
            ("raw-a.test", a_http, a_https, "Apache"),
            ("raw-n.test", n_http, n_https, "Nginx"),
        ] {
            for (scheme, port) in [("http", http), ("https", https)] {
                let url = format!("{scheme}://{host}:{port}/src/main.ts?v=1");
                let body = curl(host, port, &url, &[]);
                println!("[{server}] GET {url} -> {}", body.trim());
                let want_host = if host.starts_with("raw") { format!("host=127.0.0.1:{up}") } else { format!("host={host}:{port}") };
                for want in ["upstream ok path=/src/main.ts?v=1", &want_host, &format!("proto={scheme} "), &format!("fhost={host}:{port}"), "ffor=127.0.0.1"] {
                    if !body.contains(want) {
                        failures.push(format!("{server} {url}: lacks {want}"));
                    }
                }
                let ws = curl(
                    host,
                    port,
                    &url.replace("/src/main.ts?v=1", "/hmr"),
                    &["-i", "-N", "--http1.1", "--max-time", "3", "-H", "Connection: Upgrade", "-H", "Upgrade: websocket", "-H", "Sec-WebSocket-Version: 13", "-H", "Sec-WebSocket-Key: SGVsbG8sIHdvcmxkIQ=="],
                );
                let status = ws.lines().next().unwrap_or("").trim().to_string();
                let frame = ws.split("ws ok").nth(1).map(|r| format!("ws ok{}", r.trim_end())).unwrap_or_default();
                println!("[{server}] WS {scheme} {host} -> {status} | {frame}");
                if !status.contains("101 Switching Protocols") || !ws.contains("Sec-WebSocket-Accept: qGEgH3En71di5rrssAZTmtRTyFk=") || frame.is_empty() {
                    failures.push(format!("{server} ws {url}: {ws}"));
                }
            }
        }
        // The upstream stops: the probe sees it, the servers answer 503 / 502.
        let _ = node.kill();
        let _ = node.wait();
        std::thread::sleep(Duration::from_millis(300));
        println!("after stopping the upstream: reachable({local}) = {}", reachable(&local));
        if reachable(&local) {
            failures.push(String::from("upstream still reachable"));
        }
        for (host, port, want) in [("vite-a.test", a_http, "503"), ("vite-n.test", n_http, "502")] {
            let got = status(host, port, "/");
            println!("upstream down: {host}:{port} -> {got}");
            if got != want {
                failures.push(format!("{host} with the upstream down: {got}, want {want}"));
            }
        }
        // Back up: Apache forwards at once (`retry=0`), not after its 60 s backend retry.
        node = std::process::Command::new("node").arg(&script).arg(up.to_string()).spawn().unwrap();
        while !super::super::services::port_open(up) {
            std::thread::sleep(Duration::from_millis(100));
        }
        let back = curl("vite-a.test", a_http, &format!("http://vite-a.test:{a_http}/"), &[]);
        println!("upstream back: vite-a.test -> {}", back.trim());
        if !back.contains("upstream ok") {
            failures.push(format!("Apache after the upstream came back: {back}"));
        }
        failures
    }));
    let _ = node.kill();
    env.stop_stack();
    let failures = result.unwrap();
    assert!(failures.is_empty(), "{failures:?}");
}

/// The Sites page laid out headlessly with a proxy site whose upstream is down and the Add
/// form pointed at a Vite folder: the form turns into a proxy form with the detected port and
/// command, the list shows the target and the "upstream down" pill, no ID clashes.
#[test]
#[ignore]
fn real_proxy_form_lays_out() {
    use super::super::theme::Palette;
    use super::sites::{Proxy, Site, Web};
    use std::fs;
    let (mut env, settings) = env("proxy-ui", &[("apache_http", 18781), ("apache_https", 18782)], &[]);
    let ctx = egui::Context::default();
    super::super::theme::install_fonts(&ctx);
    super::super::theme::apply(&ctx, &settings);
    let p = Palette::from_settings(&settings);
    let app = root("proxy-ui").join("vite app");
    fs::create_dir_all(&app).unwrap();
    fs::write(app.join("package.json"), r#"{"scripts":{"dev":"vite"},"devDependencies":{"vite":"^6"}}"#).unwrap();
    fs::write(app.join("vite.config.ts"), "export default { server: { port: 5200 } }").unwrap();
    fs::write(app.join("index.html"), "<!doctype html>").unwrap();
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let target = format!("http://localhost:{free}");
    env.sites = vec![Site {
        host: String::from("down.test"),
        root: app.clone(),
        php: String::new(),
        ssl: false,
        web: Web::Apache,
        proxy: Some(Proxy { target: target.clone(), rewrite_host: false }),
        worker: false,
    }];
    env.begin_add_site();
    let form = env.form.as_mut().unwrap();
    form.root = app.display().to_string();
    form.host = String::from("vite-app.test");
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let text = loop {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| env.show_sites(ui, &p));
        });
        out.textures_delta.clear();
        let text = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        if env.upstreams.is_down(&target) && text.contains("upstream down") {
            break text;
        }
        assert!(std::time::Instant::now() < deadline, "probe: {text}");
        std::thread::sleep(Duration::from_millis(100));
    };
    let form = env.form.as_ref().unwrap();
    println!("form: proxy={} target={} command={} dev={:?}", form.proxy.on, form.proxy.target, form.proxy.command, form.proxy.dev);
    assert!(form.proxy.on && form.proxy.target == "5200" && form.proxy.command == "npm run dev", "{text}");
    for needle in ["Apache — → :", "upstream down", "Forward to", "Vite :5200", "Rewrite Host header to target", "allowedHosts: ['vite-app.test']", "Add as a site process"] {
        assert!(text.contains(needle), "lacks {needle}: {text}");
    }
    assert!(!text.contains("ID clash") && !text.contains("Double use"), "{text}");
    println!("sites page: {} text lines; list line: {}", text.lines().count(), text.lines().find(|l| l.contains('→')).unwrap_or(""));
}

/// Writes `files` (path, contents) under `dir`, a fresh folder.
fn tree(dir: &std::path::Path, files: &[(&str, &str)]) {
    let _ = std::fs::remove_dir_all(dir);
    for (file, text) in files {
        let path = dir.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
}

/// Node HTTP + WebSocket upstream (as in `real_proxy_sites`) on `port`.
fn ws_upstream(port: u16) -> std::process::Child {
    let dir = std::env::temp_dir().join("glint-proxy-upstream");
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("ws-server.js");
    std::fs::write(
        &script,
        r#"const http = require('http'), crypto = require('crypto');
const server = http.createServer((req, res) => { res.end(`upstream ok host=${req.headers.host} proto=${req.headers['x-forwarded-proto'] || ''}\n`); });
server.on('upgrade', (req, socket) => {
  socket.on('error', () => {});
  const accept = crypto.createHash('sha1').update(req.headers['sec-websocket-key'] + '258EAFA5-E914-47DA-95CA-C5AB0DC85B11').digest('base64');
  socket.write('HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ' + accept + '\r\n\r\n');
  const msg = Buffer.from('ws ok host=' + req.headers.host);
  socket.write(Buffer.concat([Buffer.from([0x81, msg.length]), msg]));
});
server.listen(Number(process.argv[2]), '127.0.0.1');
"#,
    )
    .unwrap();
    let node = std::process::Command::new("node").arg(&script).arg(port.to_string()).spawn().expect("node on PATH");
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !super::super::services::port_open(port) {
        assert!(std::time::Instant::now() < deadline, "upstream did not listen");
        std::thread::sleep(Duration::from_millis(100));
    }
    node
}

/// FrankenPHP downloaded and installed through glint into a scratch root, serving a
/// Laravel-shaped site (public/), a CodeIgniter 3 site (project root) and a proxy site to a
/// WebSocket upstream over HTTP and HTTPS. Secrets answer 403, the handshake 101, and stopping
/// leaves no frankenphp process.
#[test]
#[ignore]
fn real_frankenphp() {
    use super::sites::{Proxy, Site, Web};
    let (http, https, up) = (18891, 18892, 18893);
    let ports = [("frankenphp_http", http), ("frankenphp_https", https), ("php_port_base", 35000)];
    let (mut env, _) = env("frankenphp", &ports, &[Kind::Frankenphp, Kind::Mkcert]);
    let ver = env.active(Kind::Frankenphp).unwrap();
    let dir = env.paths.app_dir(Kind::Frankenphp, &ver);
    let php = super::frankenphp::embedded_php(&dir, &env.paths);
    println!("FrankenPHP {ver} in {}: embedded PHP {php:?}", dir.display());
    let exts = super::frankenphp::extensions(&dir, &env.paths);
    println!("php-cli extensions ({}): {}", exts.len(), exts.join(" "));
    assert!(php.is_some() && exts.iter().any(|e| e == "Core"), "{php:?} {exts:?}");
    let base = root("frankenphp");
    let laravel = base.join("lara app");
    tree(
        &laravel,
        &[
            ("artisan", "<?php"),
            ("composer.json", r#"{"require":{"php":"^8.2","ext-mbstring":"*","ext-redis":"*"}}"#),
            (".env", "APP_KEY=secret\n"),
            (".git/config", "[core]\n"),
            ("public/index.php", "<?php echo 'laravel PHP ', PHP_VERSION, ' ', PHP_SAPI, ' path=', $_SERVER['REQUEST_URI'];"),
            ("public/.env", "PUBLIC_SECRET=1\n"),
            ("public/composer.json", "{}"),
            ("public/css/app.css", "body{}"),
            ("storage/logs/laravel.log", "x"),
        ],
    );
    let ci3 = base.join("ci3 app");
    tree(
        &ci3,
        &[
            ("index.php", "<?php echo 'ci3 PHP ', PHP_VERSION;"),
            ("system/core/CodeIgniter.php", "<?php echo 'core';"),
            (".env", "SECRET=1\n"),
            ("composer.json", "{}"),
            (".git/config", "[core]\n"),
            ("application/config/database.php", "<?php echo 'db password';"),
            ("application/logs/log-2026-12-01.php", "ERROR - x"),
            ("assets/app.css", "body{}"),
        ],
    );
    let missing = super::octane::missing_exts(&super::octane::required_exts(&laravel), &exts);
    println!("lara app composer.json ext-* missing from FrankenPHP: {missing:?}");
    let mut node = ws_upstream(up);
    let site = |host: &str, root: &std::path::Path| Site { host: host.to_string(), root: root.to_path_buf(), php: String::new(), ssl: true, web: Web::Frankenphp, proxy: None, worker: false };
    env.sites = vec![
        site("lara.test", &laravel.join("public")),
        site("ci3.test", &ci3),
        Site { proxy: Some(Proxy { target: format!("http://127.0.0.1:{up}"), rewrite_host: false }), ..site("ws.test", std::path::Path::new("")) },
        Site { proxy: Some(Proxy { target: format!("http://127.0.0.1:{up}"), rewrite_host: true }), ssl: false, ..site("wsr.test", std::path::Path::new("")) },
    ];
    println!("validate: {:?}", { env.write_frankenphp().unwrap(); env.check_frankenphp() });
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.start_web().unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while ![http, https].into_iter().all(super::super::services::port_open) {
            assert!(std::time::Instant::now() < deadline, "frankenphp ports did not open");
            std::thread::sleep(Duration::from_millis(200));
        }
        let mut failures = Vec::new();
        for (host, want) in [("lara.test", "laravel PHP "), ("ci3.test", "ci3 PHP ")] {
            for (scheme, port) in [("http", http), ("https", https)] {
                for path in ["/", "/some/route?x=1"] {
                    let body = curl(host, port, &format!("{scheme}://{host}:{port}{path}"), &[]);
                    println!("GET {scheme}://{host}:{port}{path} -> {body}");
                    if !body.starts_with(want) || !body.contains(php.as_deref().unwrap_or("?")) {
                        failures.push(format!("{scheme} {host}{path}: {body}"));
                    }
                }
            }
        }
        for (host, path, want) in [
            ("lara.test", "/css/app.css", "200"),
            ("lara.test", "/.env", "403"),
            ("lara.test", "/.git/config", "403"),
            ("lara.test", "/composer.json", "403"),
            ("ci3.test", "/assets/app.css", "200"),
            ("ci3.test", "/.env", "403"),
            ("ci3.test", "/.ENV", "403"),
            ("ci3.test", "/.git/config", "403"),
            ("ci3.test", "/composer.json", "403"),
            ("ci3.test", "/Composer.JSON", "403"),
            ("ci3.test", "/application/config/database.php", "403"),
            ("ci3.test", "/application/logs/log-2026-12-01.php", "403"),
            ("ci3.test", "/system/core/CodeIgniter.php", "403"),
        ] {
            let got = status(host, http, path);
            println!("[FrankenPHP] GET {host}{path} -> {got}");
            if got != want {
                failures.push(format!("{host}{path}: {got}, want {want}"));
            }
        }
        for (host, scheme, port) in [("ws.test", "http", http), ("ws.test", "https", https), ("wsr.test", "http", http)] {
            let url = format!("{scheme}://{host}:{port}/hmr");
            let body = curl(host, port, &url, &[]);
            println!("GET {url} -> {}", body.trim());
            let want_host = if host == "wsr.test" { format!("host=127.0.0.1:{up}") } else { format!("host={host}:{port}") };
            if !body.contains("upstream ok") || !body.contains(&want_host) {
                failures.push(format!("proxy {url}: {body}"));
            }
            let ws = curl(host, port, &url, &["-i", "-N", "--http1.1", "--max-time", "3", "-H", "Connection: Upgrade", "-H", "Upgrade: websocket", "-H", "Sec-WebSocket-Version: 13", "-H", "Sec-WebSocket-Key: SGVsbG8sIHdvcmxkIQ=="]);
            let status = ws.lines().next().unwrap_or("").trim().to_string();
            let frame = ws.split("ws ok").nth(1).map(|r| format!("ws ok{}", r.trim_end())).unwrap_or_default();
            println!("WS {url} -> {status} | {frame}");
            if !status.contains("101") || frame.is_empty() {
                failures.push(format!("ws {url}: {ws}"));
            }
        }
        failures
    }));
    let _ = node.kill();
    env.stop_stack();
    std::thread::sleep(Duration::from_millis(500));
    let open: Vec<u16> = [http, https].into_iter().filter(|p| super::super::services::port_open(*p)).collect();
    let left = std::process::Command::new("tasklist").args(["/FI", "IMAGENAME eq frankenphp.exe", "/NH"]).output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    println!("after stop: ports still open {open:?}; tasklist: {left}");
    // A broken custom include is reported before start, like `httpd -t`.
    let custom = super::frankenphp::custom_site(&env.paths, "ci3.test");
    std::fs::write(&custom, "bogus_directive_glint 1\n").unwrap();
    let check = env.check_frankenphp();
    let start = env.start_frankenphp();
    std::fs::write(&custom, "# restored\n").unwrap();
    println!("broken custom include: validate -> {check:?}; start -> {start:?}");
    assert!(check.is_err() && start.is_err() && !env.sup.is_running("frankenphp"));
    let failures = result.unwrap();
    assert!(failures.is_empty(), "{failures:?}");
    assert!(open.is_empty() && !left.contains("frankenphp.exe"), "{open:?} {left}");
}

/// The Sites form on FrankenPHP for a Laravel folder: embedded PHP shown instead of the PHP
/// picker, worker mode disabled with the octane:install hint, the ext-* warning, Octane state.
#[test]
#[ignore]
fn real_frankenphp_form_lays_out() {
    use super::super::theme::Palette;
    use super::sites::Web;
    let (mut env, settings) = env("frankenphp", &[("frankenphp_http", 18891), ("frankenphp_https", 18892)], &[Kind::Frankenphp]);
    let ctx = egui::Context::default();
    super::super::theme::install_fonts(&ctx);
    super::super::theme::apply(&ctx, &settings);
    let p = Palette::from_settings(&settings);
    let app = root("frankenphp").join("form app");
    let config = "<?php return ['server' => env('OCTANE_SERVER', 'roadrunner')];";
    tree(&app, &[("artisan", "<?php"), ("public/index.php", "<?php"), ("composer.json", r#"{"require":{"laravel/octane":"^2","ext-redis":"*","ext-mbstring":"*"}}"#), ("config/octane.php", config)]);
    let frame = |env: &mut EnvState| -> String {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| env.show_sites(ui, &p));
        });
        out.textures_delta.clear();
        out.shapes.iter().filter_map(|s| if let egui::Shape::Text(t) = &s.shape { Some(t.galley.text().to_string()) } else { None }).collect::<Vec<_>>().join("\n")
    };
    env.begin_add_site();
    let form = env.form.as_mut().unwrap();
    form.root = app.display().to_string();
    form.host = String::from("form-app.test");
    form.web = Web::Frankenphp;
    frame(&mut env);
    let text = frame(&mut env);
    for needle in ["built in (FrankenPHP", "Worker mode (Laravel Octane)", "octane:install --server=frankenphp", "requires ext-redis", "Octane: installed (roadrunner)", "Use octane:start", "FrankenPHP ignores .htaccess"] {
        assert!(text.contains(needle), "lacks {needle}: {text}");
    }
    assert!(!text.contains("Select version") && !text.contains("ID clash"), "{text}");
    println!("{}", text.lines().filter(|l| l.contains("built in") || l.contains("ext-") || l.contains("Octane") || l.contains("Worker")).collect::<Vec<_>>().join("\n"));
    // With Octane's worker script the box can be ticked; the site saves with worker mode.
    std::fs::write(app.join("public").join(super::frankenphp::WORKER), "<?php").unwrap();
    env.form.as_mut().unwrap().worker = true;
    frame(&mut env);
    let saved = super::frankenphp::site_block(
        &super::sites::Site { host: String::from("form-app.test"), root: app.join("public"), php: String::new(), ssl: false, web: Web::Frankenphp, proxy: None, worker: true },
        18891,
        18892,
        None,
        &env.paths.logs(),
        std::path::Path::new("x.caddy"),
    );
    assert!(saved.contains("worker {"), "{saved}");
}

/// A real `laravel/laravel` with Octane on FrankenPHP worker mode: create-project and the
/// Octane install run through the site form's install task (FrankenPHP's PHP + Composer on
/// PATH), then the site serves through `frankenphp-worker.php`; a closure `static` counter
/// that keeps counting proves the app stayed booted between requests.
#[test]
#[ignore]
fn real_octane_frankenphp_worker() {
    use super::sites::{Site, Web};
    let http = 18895;
    let (mut env, _) = env("frankenphp", &[("frankenphp_http", http), ("frankenphp_https", 18896)], &[Kind::Frankenphp, Kind::Composer, Kind::Mkcert]);
    env.write_shims().unwrap();
    let base = root("frankenphp");
    let app = base.join("octane app");
    let run = |env: &mut EnvState, what: &str, secs: u64| {
        // The Sites page polls the task every frame; here the loop does.
        let deadline = std::time::Instant::now() + Duration::from_secs(secs);
        while env.octane_task.as_mut().unwrap().poll() {
            assert!(std::time::Instant::now() < deadline, "timeout: {what}");
            std::thread::sleep(Duration::from_millis(200));
        }
        let task = env.octane_task.take().unwrap();
        let tail: Vec<&String> = task.lines.iter().rev().take(12).collect::<Vec<_>>().into_iter().rev().collect();
        println!("--- {what}: {:?}\n{}", task.done, tail.iter().map(|s| s.as_str()).collect::<Vec<_>>().join("\n"));
        assert_eq!(task.done, Some(true), "{what}");
    };
    if !app.join("artisan").is_file() {
        let _ = std::fs::remove_dir_all(&app);
        let site = Site { host: String::new(), root: base.clone(), php: String::new(), ssl: false, web: Web::Frankenphp, proxy: None, worker: false };
        let path = super::platform::prepend_path(&std::env::var_os("PATH").unwrap_or_default(), &env.site_tool_path(&site));
        let line = String::from("php -v && composer create-project laravel/laravel \"octane app\" --prefer-dist --no-interaction");
        env.octane_task = Some(super::octane::Task::spawn(String::from("create-project"), base.clone(), vec![line], move |l| {
            let mut cmd = super::siteprocs::shell(l);
            cmd.env("PATH", &path);
            cmd
        }));
        run(&mut env, "composer create-project", 900);
    }
    std::fs::write(
        app.join("routes").join("glint.php"),
        "<?php\nIlluminate\\Support\\Facades\\Route::get('/glint-worker', function () { static $n = 0; $n++; return ['n' => $n, 'php' => PHP_VERSION, 'sapi' => PHP_SAPI]; });\n",
    )
    .unwrap();
    let web = app.join("routes").join("web.php");
    let routes = std::fs::read_to_string(&web).unwrap();
    if !routes.contains("glint.php") {
        std::fs::write(&web, format!("{routes}\nrequire __DIR__.'/glint.php';\n")).unwrap();
    }
    if !app.join("public").join(super::frankenphp::WORKER).is_file() {
        env.begin_add_site();
        let form = env.form.as_mut().unwrap();
        form.root = app.display().to_string();
        form.web = Web::Frankenphp;
        env.start_octane_install("frankenphp");
        run(&mut env, "octane install", 900);
    }
    assert!(app.join("public").join(super::frankenphp::WORKER).is_file(), "octane:install wrote the worker script");
    // A root made before pdo_sqlite was a default extension gets it now, as a fresh install would.
    let fp = env.paths.app_dir(Kind::Frankenphp, &env.active(Kind::Frankenphp).unwrap());
    super::phpini::prepare(&fp).unwrap();
    let site = Site { host: String::new(), root: app.clone(), php: String::new(), ssl: false, web: Web::Frankenphp, proxy: None, worker: false };
    let path = super::platform::prepend_path(&std::env::var_os("PATH").unwrap_or_default(), &env.site_tool_path(&site));
    env.octane_task = Some(super::octane::Task::spawn(String::from("migrate"), app.clone(), vec![String::from("php artisan migrate --force --no-interaction")], move |l| {
        let mut cmd = super::siteprocs::shell(l);
        cmd.env("PATH", &path);
        cmd
    }));
    run(&mut env, "migrate", 300);
    println!("octane state: {}", super::octane::detect(&app).label());
    env.sites = vec![Site { host: String::from("octane.test"), root: app.join("public"), php: String::new(), ssl: true, web: Web::Frankenphp, proxy: None, worker: true }];
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.start_web().unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        while !super::super::services::port_open(http) {
            assert!(std::time::Instant::now() < deadline, "port");
            std::thread::sleep(Duration::from_millis(200));
        }
        let bodies: Vec<String> = (0..3).map(|_| curl("octane.test", http, &format!("http://octane.test:{http}/glint-worker"), &["--max-time", "30"])).collect();
        for b in &bodies {
            println!("GET /glint-worker -> {}", b.chars().take(300).collect::<String>());
        }
        println!("GET / -> {}", status("octane.test", http, "/"));
        let tls = curl("octane.test", 18896, "https://octane.test:18896/glint-worker", &["--max-time", "30"]);
        println!("GET https /glint-worker -> {}", tls.chars().take(300).collect::<String>());
        assert!(tls.contains("\"n\":"), "{tls}");
        bodies
    }));
    let log = std::fs::read_to_string(env.paths.logs().join("frankenphp.log")).unwrap_or_default();
    println!("frankenphp.log (worker lines): {}", log.lines().filter(|l| l.contains("worker")).take(4).collect::<Vec<_>>().join("\n"));
    env.stop_stack();
    let bodies = result.unwrap();
    assert!(bodies[0].contains("\"n\":1") && bodies[2].contains("\"n\":3"), "{}", bodies[0].chars().take(300).collect::<String>());
}

/// RoadRunner installed through glint (download into the scratch root), `rr --version` through
/// its shim.
#[test]
#[ignore]
fn real_roadrunner_shim() {
    let (env, _) = env("roadrunner", &[], &[Kind::Roadrunner]);
    let ver = env.active(Kind::Roadrunner).unwrap();
    env.write_shims().unwrap();
    let shim = env.shim_dir().join(if cfg!(windows) { "rr.cmd" } else { "rr" });
    let out = if cfg!(windows) {
        std::process::Command::new("cmd").arg("/C").arg(&shim).arg("--version").output().unwrap()
    } else {
        std::process::Command::new(&shim).arg("--version").output().unwrap()
    };
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    println!("RoadRunner {ver}: {} --version -> {text}", shim.display());
    assert!(out.status.success() && text.contains(&ver), "{text} {}", String::from_utf8_lossy(&out.stderr));
}

fn tree_size(dir: &std::path::Path) -> u64 {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| match std::fs::symlink_metadata(e.path()) {
            Ok(m) if m.is_dir() => tree_size(&e.path()),
            Ok(m) => m.len(),
            Err(_) => 0,
        })
        .sum()
}

/// The newest Zig, uv and pnpm from their live indexes, downloaded and installed through glint
/// (sha256 checked) into `%TEMP%\glint-rt\langtools` with APPDATA/LOCALAPPDATA/XDG_* there too,
/// then used through their shims: `zig cc` builds and runs a C program, uv makes a project and
/// runs it on a Python it fetches into glint's data, pnpm inits a package. Everything is removed
/// at the end; the user's own uv/pnpm/zig folders and the Windows Python registry must not change.
#[test]
#[ignore]
fn real_zig_uv_pnpm() {
    use std::fs;
    use std::path::Path;
    use std::process::{Command, Stdio};
    let var = |name: &str| PathBuf::from(std::env::var_os(name).unwrap_or_default());
    let home = var(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
    let mut user_dirs = vec![home.join(".cache").join("uv"), home.join(".cache").join("zig"), home.join(".local").join("share").join("uv"), home.join(".local").join("share").join("pnpm"), home.join(".local").join("bin")];
    if cfg!(windows) {
        let (local, roaming) = (var("LOCALAPPDATA"), var("APPDATA"));
        user_dirs.extend(["uv", "pnpm", "pnpm-cache", "pnpm-state", "zig"].map(|d| local.join(d)));
        user_dirs.push(roaming.join("uv"));
    }
    let snapshot = |dirs: &[PathBuf]| dirs.iter().map(|d| (d.clone(), fs::metadata(d).ok().and_then(|m| m.modified().ok()))).collect::<Vec<_>>();
    let user_before = snapshot(&user_dirs);
    let registry = || cfg!(windows) && Command::new("reg").args(["query", r"HKCU\Software\Python\Astral"]).output().is_ok_and(|o| o.status.success());
    let reg_before = registry();

    let root = std::env::temp_dir().join("glint-rt").join("langtools");
    let _ = fs::remove_dir_all(&root);
    let config = root.join("config");
    fs::create_dir_all(&config).unwrap();
    for name in ["APPDATA", "LOCALAPPDATA", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME"] {
        std::env::set_var(name, &config);
    }
    // Only the shims may point these tools somewhere.
    for (name, _) in std::env::vars() {
        if name.starts_with("UV_") || name.starts_with("PNPM_") || name.starts_with("ZIG_") || name.to_ascii_lowercase().starts_with("npm_config_") {
            std::env::remove_var(name);
        }
    }
    let mut settings = Settings::default();
    settings.env_root = root.join("data").display().to_string();
    settings.env_autostart = false;
    let mut env = EnvState::load(&settings);
    let data = env.paths.root.clone();
    assert!(data.starts_with(&root));

    for kind in [Kind::Zig, Kind::Uv, Kind::Pnpm] {
        let live = catalog::fetch_index(kind).unwrap();
        let rel = catalog::merged(catalog::pinned(kind), live).into_iter().find(|r| r.tags.iter().any(|t| t == "latest")).unwrap();
        let expected = rel.sha256.clone().unwrap_or_else(|| panic!("{} {} has no sha256", kind.label(), rel.version));
        let started = std::time::Instant::now();
        env.start_install(rel.clone()).unwrap();
        wait(&mut env, kind.label(), 900, |e| e.job.is_none());
        assert!(env.last_error.is_none(), "{:?}", env.last_error);
        assert_eq!(env.active(kind).as_deref(), Some(rel.version.as_str()));
        let file = env.paths.downloads().join(&rel.file);
        let actual = super::platform::sha256(&file).unwrap();
        assert!(actual.eq_ignore_ascii_case(&expected));
        println!(
            "{} {}: {} ({}), sha256 {actual} matches the index; installed in {:?} to {} ({})",
            kind.label(),
            rel.version,
            rel.url,
            super::fetch::human_size(fs::metadata(&file).unwrap().len()),
            started.elapsed(),
            env.paths.app_dir(kind, &rel.version).display(),
            super::fetch::human_size(tree_size(&env.paths.app_dir(kind, &rel.version))),
        );
    }
    env.write_shims().unwrap();
    let shim = |name: &str| env.shim_dir().join(if cfg!(windows) { format!("{name}.cmd") } else { name.to_string() });
    let run = |dir: &Path, name: &str, args: &[&str], extra: &[(&str, &str)]| -> String {
        let out = Command::new(shim(name)).args(args).envs(extra.iter().copied()).current_dir(dir).stdin(Stdio::null()).output().unwrap();
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)).trim().to_string();
        println!("$ {name} {} -> {text}", args.join(" "));
        assert!(out.status.success(), "{name} {args:?} failed: {text}");
        text
    };
    let under = |text: &str, dir: &Path| {
        let p = PathBuf::from(text.lines().last().unwrap_or("").trim());
        assert!(p.starts_with(dir), "{} is not under {}", p.display(), dir.display());
    };
    let work = root.join("work");

    // Zig: version, then a C program through `zig cc`.
    let zig_ver = env.active(Kind::Zig).unwrap();
    let dir = work.join("zig");
    fs::create_dir_all(&dir).unwrap();
    assert_eq!(run(&dir, "zig", &["version"], &[]), zig_ver);
    fs::write(dir.join("hello.c"), "#include <stdio.h>\nint main(void) { printf(\"hello from zig cc\\n\"); return 0; }\n").unwrap();
    let exe = dir.join(if cfg!(windows) { "hello.exe" } else { "hello" });
    run(&dir, "zig", &["cc", "hello.c", "-o", &exe.to_string_lossy()], &[]);
    let out = Command::new(&exe).output().unwrap();
    println!("$ {} -> {}", exe.display(), String::from_utf8_lossy(&out.stdout).trim());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "hello from zig cc");
    let zig_env = run(&dir, "zig", &["env"], &[]);
    let cache = data.join("data").join("zig").to_string_lossy().replace('\\', "\\\\");
    assert!(zig_env.contains(&cache), "zig's global cache is glint's: {zig_env}");

    // uv: a project run on a uv-managed Python, which uv fetches into glint's data.
    let uv_ver = env.active(Kind::Uv).unwrap();
    let dir = work.join("uv");
    fs::create_dir_all(&dir).unwrap();
    assert!(run(&dir, "uv", &["--version"], &[]).starts_with(&format!("uv {uv_ver}")));
    let managed = [("UV_MANAGED_PYTHON", "1")];
    run(&dir, "uv", &["init", "hello-uv", "--vcs", "none", "--no-workspace"], &managed);
    let project = dir.join("hello-uv");
    fs::write(project.join("hello.py"), "import sys\nprint(f\"hello from uv on Python {sys.version_info.major}.{sys.version_info.minor}\")\n").unwrap();
    assert!(run(&project, "uv", &["run", "hello.py"], &managed).contains("hello from uv on Python 3."));
    let uv_data = data.join("data").join("uv");
    under(&run(&project, "uv", &["run", "python", "-c", "import sys; print(sys.base_prefix)"], &managed), &uv_data.join("python"));
    under(&run(&dir, "uv", &["cache", "dir"], &[]), &uv_data.join("cache"));
    under(&run(&dir, "uv", &["python", "dir"], &[]), &uv_data.join("python"));
    under(&run(&dir, "uv", &["python", "dir", "--bin"], &[]), &uv_data.join("bin"));
    under(&run(&dir, "uv", &["tool", "dir"], &[]), &uv_data.join("tools"));
    under(&run(&dir, "uv", &["tool", "dir", "--bin"], &[]), &uv_data.join("bin"));
    run(&dir, "uv", &["python", "list", "--only-installed"], &[]);

    // pnpm: version and `pnpm init`; its store lives under PNPM_HOME in glint's data.
    let pnpm_ver = env.active(Kind::Pnpm).unwrap();
    let dir = work.join("pnpm");
    fs::create_dir_all(&dir).unwrap();
    assert_eq!(run(&dir, "pnpm", &["--version"], &[]), pnpm_ver);
    run(&dir, "pnpm", &["init"], &[]);
    let manifest = fs::read_to_string(dir.join("package.json")).unwrap();
    println!("package.json:\n{manifest}");
    assert!(manifest.contains("\"name\": \"pnpm\""), "{manifest}");
    under(&run(&dir, "pnpm", &["store", "path"], &[]), &data.join("data").join("pnpm"));
    assert!(shim("pnpx").is_file());

    let size = |p: &Path| super::fetch::human_size(tree_size(p));
    println!(
        "sizes: downloads {}, apps {}, data/zig {}, data/uv {} (python {}, cache {}), data/pnpm {}, work {}, whole scratch root {}",
        size(&env.paths.downloads()),
        size(&data.join("apps")),
        size(&data.join("data").join("zig")),
        size(&uv_data),
        size(&uv_data.join("python")),
        size(&uv_data.join("cache")),
        size(&data.join("data").join("pnpm")),
        size(&work),
        size(&root),
    );
    let total = tree_size(&root);
    for (kind, ver) in [(Kind::Zig, zig_ver), (Kind::Uv, uv_ver), (Kind::Pnpm, pnpm_ver)] {
        super::fetch::uninstall(&env.paths, kind, &ver).unwrap();
    }
    env.refresh();
    assert!([Kind::Zig, Kind::Uv, Kind::Pnpm].iter().all(|k| env.versions(*k).is_empty()));
    drop(env);
    fs::remove_dir_all(&root).unwrap();
    assert!(!root.exists());
    println!("removed {} ({})", root.display(), super::fetch::human_size(total));
    assert_eq!(snapshot(&user_dirs), user_before, "the user's own uv/pnpm/zig folders changed");
    assert_eq!(registry(), reg_before, r"HKCU\Software\Python\Astral changed");
    println!("user folders unchanged ({} checked); HKCU\\Software\\Python\\Astral present before/after: {reg_before}", user_dirs.len());
}