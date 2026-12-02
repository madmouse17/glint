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
            .find(|p| p.file_name().and_then(|n| n.to_str()).and_then(catalog::guess_file).is_some_and(|(k, _)| k == kind))
            .unwrap_or_else(|| panic!("no {} archive in {}", kind.label(), downloads().display()))
            .clone();
        println!("installing {} from {}", kind.label(), archive.display());
        env.install_local(archive);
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
    env.sites = vec![Site { host: String::from("ci3.test"), root: app.clone(), php, ssl: false, web: Web::Apache }];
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