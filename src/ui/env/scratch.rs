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
    env.sites = vec![Site { host: String::from("ci3.test"), root: app.clone(), php, ssl: false, web: Web::Apache, proxy: None }];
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