//! Environment > <engine> > <version>: its config files (editable), the files glint generates
//! (read-only), and its logs (tail view).

use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use eframe::egui::{self, FontId, RichText, Ui};

use super::super::icons::Icon;
use super::super::theme::Palette;
use super::super::{action_button, badge, card, ghost_button, open_path};
use super::engines::{self, Run};
use super::paths::{EnvPaths, Kind};
use super::platform::run_hidden;
use super::{apache, frankenphp, mysql, nginx, phpini, xdebug, EnvState};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Role {
    /// The user's file; glint never rewrites it.
    Config,
    /// Rewritten by glint; shown read-only.
    Generated,
    Log,
    /// php.ini's extension lines as a checklist.
    Extensions,
    /// The extensions an embedded PHP (FrankenPHP) loads, read-only; the path is the install dir.
    Loaded,
    /// The Xdebug switch and IDE hints of a PHP version; the path is its php.ini.
    Xdebug,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Restart {
    /// A web server (Apache, Nginx): its config check runs before a restart.
    Web(Kind),
    Php(String),
    /// A database or templated service: (kind, version).
    Service(Kind, String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct FileSpec {
    pub label: String,
    pub path: PathBuf,
    pub role: Role,
    pub restart: Option<Restart>,
}

fn spec(label: impl Into<String>, path: PathBuf, role: Role, restart: Option<Restart>) -> FileSpec {
    FileSpec { label: label.into(), path, role, restart }
}

/// The files the detail view lists for one installed version. The database shutdown cnf is
/// left out on purpose: it holds a password.
pub fn files_for(kind: Kind, ver: &str, paths: &EnvPaths, hosts: &[String]) -> Vec<FileSpec> {
    let logs = paths.logs();
    let engine = engines::get(kind);
    let slug = engine.slug;
    match engine.run {
        Run::None => Vec::new(),
        Run::PhpPool => {
            let ini = paths.app_dir(kind, ver).join("php.ini");
            let php = Some(Restart::Php(ver.to_string()));
            let mut out = vec![
                spec("php.ini", ini.clone(), Role::Config, php.clone()),
                spec("Extensions", ini.clone(), Role::Extensions, php),
                spec("Xdebug", ini, Role::Xdebug, None),
            ];
            if cfg!(windows) {
                out.extend((0..4).map(|i| spec(format!("php-cgi pool {i} log"), logs.join(format!("php-{ver}-{i}.log")), Role::Log, None)));
            } else {
                out.push(spec(String::from("php-fpm log"), logs.join(format!("php-{ver}-0.log")), Role::Log, None));
            }
            out
        }
        Run::Apache => {
            let conf = paths.conf_apache();
            let apache = Some(Restart::Web(kind));
            let mut out = vec![
                spec("custom.conf", conf.join("custom.conf"), Role::Config, apache.clone()),
                spec("httpd.conf", conf.join("httpd.conf"), Role::Generated, None),
                spec("error.log", logs.join("apache-error.log"), Role::Log, None),
                spec("apache.log", logs.join("apache.log"), Role::Log, None),
            ];
            for host in hosts {
                out.push(spec(format!("{host} custom"), apache::custom_vhost(paths, host), Role::Config, apache.clone()));
                out.push(spec(format!("{host} vhost"), paths.vhosts().join(format!("{host}.conf")), Role::Generated, None));
                for log in ["error", "access", "ssl-error", "ssl-access"] {
                    out.push(spec(format!("{host} {log}.log"), logs.join(format!("{host}-{log}.log")), Role::Log, None));
                }
            }
            out
        }
        Run::Nginx => {
            let web = Some(Restart::Web(kind));
            let mut out = vec![
                spec("custom.conf", nginx::custom_main(paths), Role::Config, web.clone()),
                spec("nginx.conf", nginx::conf_dir(paths).join("nginx.conf"), Role::Generated, None),
                spec("error.log", logs.join("nginx-error.log"), Role::Log, None),
                spec("nginx.log", logs.join("nginx.log"), Role::Log, None),
            ];
            for host in hosts {
                out.push(spec(format!("{host} custom"), nginx::custom_site(paths, host), Role::Config, web.clone()));
                out.push(spec(format!("{host} server"), nginx::sites_dir(paths).join(format!("{host}.conf")), Role::Generated, None));
                for log in ["error", "access", "ssl-error", "ssl-access"] {
                    out.push(spec(format!("{host} {log}.log"), logs.join(format!("{host}-nginx-{log}.log")), Role::Log, None));
                }
            }
            out
        }
        Run::Frankenphp => {
            let web = Some(Restart::Web(kind));
            let dir = paths.app_dir(kind, ver);
            let mut out = vec![
                spec("custom.caddy", frankenphp::custom_main(paths), Role::Config, web.clone()),
                spec("Caddyfile", frankenphp::caddyfile(paths), Role::Generated, None),
                spec("php.ini", dir.join("php.ini"), Role::Config, web.clone()),
                spec("PHP extensions", dir, Role::Loaded, None),
                spec("frankenphp.log", logs.join("frankenphp.log"), Role::Log, None),
            ];
            for host in hosts {
                out.push(spec(format!("{host} custom"), frankenphp::custom_site(paths, host), Role::Config, web.clone()));
                out.push(spec(format!("{host} access.log"), logs.join(format!("{host}-frankenphp-access.log")), Role::Log, None));
            }
            out
        }
        Run::Sql(sql) => {
            let datadir = paths.data_ver(kind, ver);
            let custom = mysql::custom_ini_path(sql, &datadir);
            let ini = mysql::ini_path(sql, &datadir);
            let name = |path: &Path| path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            vec![
                spec(name(&custom), custom, Role::Config, Some(Restart::Service(kind, ver.to_string()))),
                spec(name(&ini), ini, Role::Generated, None),
                spec(format!("{slug}-{ver}.log"), logs.join(format!("{slug}-{ver}.log")), Role::Log, None),
            ]
        }
        Run::Simple(simple) => {
            let conf = paths.conf(kind);
            let mut out = Vec::new();
            if let Some((name, _)) = simple.custom {
                out.push(spec(name, conf.join(name), Role::Config, Some(Restart::Service(kind, ver.to_string()))));
            }
            if let Some(generate) = simple.conf {
                // Only the file names matter here; the contents are rewritten at every start.
                let ctx = engines::Ctx { dir: paths.app_dir(kind, ver), data: paths.data(kind), conf: conf.clone(), logs: logs.clone(), ports: Vec::new() };
                for (name, _) in generate(&ctx) {
                    out.push(spec(name, conf.join(name), Role::Generated, None));
                }
            }
            out.push(spec(format!("{slug}.log"), logs.join(format!("{slug}.log")), Role::Log, None));
            out
        }
    }
}

const MAX_EDIT: u64 = 2 * 1024 * 1024;

/// Text for the editor with `\n` endings, plus whether the file used CRLF. A missing file is empty.
pub fn load_text(path: &Path) -> Result<(String, bool), String> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((String::new(), cfg!(windows))),
        Err(e) => return Err(format!("Could not read {}: {e}", path.display())),
    };
    if bytes.len() as u64 > MAX_EDIT {
        return Err(format!("{} is larger than 2 MB; open it in an external editor", path.display()));
    }
    if bytes.contains(&0) {
        return Err(format!("{} looks binary", path.display()));
    }
    let text = String::from_utf8(bytes).map_err(|_| format!("{} is not UTF-8 text", path.display()))?;
    let crlf = text.contains("\r\n");
    Ok((text.replace("\r\n", "\n"), crlf))
}

pub fn bak_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(".bak");
    path.with_file_name(name)
}

/// Atomic save: temp file, one `.bak` of the previous content, then rename over the original.
pub fn save_text(path: &Path, text: &str, crlf: bool) -> Result<(), String> {
    let body = if crlf { text.replace('\n', "\r\n") } else { text.to_string() };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Could not create {}: {e}", parent.display()))?;
    }
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    fs::write(&tmp, body).map_err(|e| format!("Could not write {}: {e}", tmp.display()))?;
    if path.is_file() {
        fs::copy(path, bak_path(path)).map_err(|e| format!("Could not back up {}: {e}", path.display()))?;
    }
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("Could not replace {}: {e}", path.display())
    })
}

pub fn restore_backup(path: &Path) -> Result<(), String> {
    fs::copy(bak_path(path), path)
        .map(|_| ())
        .map_err(|e| format!("Could not restore {}: {e}", path.display()))
}

/// The last `lines` lines (reads at most the last 256 KB), starting after byte `from`.
fn tail(path: &Path, lines: usize, from: u64) -> String {
    let Ok(mut file) = fs::File::open(path) else {
        return String::from("(no log yet)");
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let start = len.saturating_sub(256 * 1024).max(from.min(len));
    let mut buf = Vec::new();
    if file.seek(SeekFrom::Start(start)).is_err() || file.read_to_end(&mut buf).is_err() {
        return String::from("(could not read the log)");
    }
    let text = String::from_utf8_lossy(&buf).replace("\r\n", "\n");
    let all: Vec<&str> = text.lines().collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

fn file_len(path: &Path) -> u64 {
    fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

enum Leave {
    Select(usize),
    Back,
}

pub(super) struct Detail {
    pub kind: Kind,
    pub ver: String,
    files: Vec<FileSpec>,
    sel: Option<usize>,
    text: String,
    original: String,
    crlf: bool,
    load_error: Option<String>,
    notice: Option<(bool, String)>,
    can_restore: bool,
    search: String,
    search_open: bool,
    search_from: usize,
    follow: bool,
    log_from: u64,
    log_text: String,
    log_at: f64,
    leave: Option<Leave>,
    xdebug: xdebug::Panel,
    /// Rust: `rustc -V`, `cargo -V` and rustup's toolchain list, read once on open.
    info: String,
}

impl Detail {
    pub(super) fn new(kind: Kind, ver: String, paths: &EnvPaths, hosts: &[String]) -> Self {
        let files = files_for(kind, &ver, paths, hosts);
        let info = if kind == Kind::Rust { super::rust::summary(paths, &ver) } else { String::new() };
        let mut d = Self {
            kind,
            ver,
            files,
            sel: None,
            text: String::new(),
            original: String::new(),
            crlf: cfg!(windows),
            load_error: None,
            notice: None,
            can_restore: false,
            search: String::new(),
            search_open: false,
            search_from: 0,
            follow: false,
            log_from: 0,
            log_text: String::new(),
            log_at: 0.0,
            leave: None,
            xdebug: xdebug::Panel::default(),
            info,
        };
        if !d.files.is_empty() {
            d.select(0);
        }
        d
    }

    /// True when the editor holds unsaved text; the app's Ctrl+S then saves this file.
    pub(super) fn editing(&self) -> bool {
        self.current().is_some_and(|f| f.role == Role::Config)
    }

    fn dirty(&self) -> bool {
        self.editing() && self.text != self.original
    }

    fn current(&self) -> Option<&FileSpec> {
        self.sel.and_then(|i| self.files.get(i))
    }

    fn select(&mut self, i: usize) {
        self.sel = Some(i);
        self.notice = None;
        self.can_restore = false;
        self.load_error = None;
        self.log_from = 0;
        self.log_at = 0.0;
        self.search_from = 0;
        let Some(file) = self.files.get(i).cloned() else { return };
        if matches!(file.role, Role::Config | Role::Generated) {
            match load_text(&file.path) {
                Ok((text, crlf)) => {
                    self.text = text.clone();
                    self.original = text;
                    self.crlf = crlf;
                }
                Err(e) => {
                    self.text.clear();
                    self.original.clear();
                    self.load_error = Some(e);
                }
            }
        }
    }
}

impl EnvState {
    /// The Environment page owns Ctrl+S while a config file is open in the editor.
    pub(crate) fn editor_focus(&self) -> bool {
        self.detail.as_ref().is_some_and(Detail::editing)
    }

    fn validate(&self, restart: &Restart) -> Result<String, String> {
        let output = |cmd: &mut Command| -> Result<(bool, String), String> {
            let out = run_hidden(cmd)
                .stdin(Stdio::null())
                .output()
                .map_err(|e| format!("Could not run the validator: {e}"))?;
            let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            Ok((out.status.success(), text.trim().to_string()))
        };
        let (ok, text) = match restart {
            Restart::Web(Kind::Nginx) => {
                let mut cmd = self.nginx_command()?;
                output(cmd.arg("-t"))?
            }
            Restart::Web(Kind::Frankenphp) => match self.check_frankenphp() {
                Ok(text) => (true, text),
                Err(text) => (false, text),
            },
            Restart::Web(_) => {
                let root = self.apache_root()?;
                output(
                    Command::new(engines::resolve(&root, engines::get(Kind::Apache).exe))
                        .arg("-t")
                        .arg("-f")
                        .arg(self.paths.conf_apache().join("httpd.conf")),
                )?
            }
            Restart::Php(ver) => {
                let dir = self.paths.app_dir(Kind::Php, ver);
                let (ok, text) = output(Command::new(engines::resolve(&dir, "php")).arg("-c").arg(dir.join("php.ini")).arg("-m"))?;
                // `php -m` exits 0 even with startup warnings; those are what the user needs to see.
                let warnings: Vec<&str> = text
                    .lines()
                    .filter(|l| l.contains("Warning") || l.contains("Error") || l.contains("Fatal"))
                    .collect();
                if warnings.is_empty() {
                    (ok, String::from("php -m: no startup warnings"))
                } else {
                    (false, warnings.join("\n"))
                }
            }
            Restart::Service(kind, ver) => match engines::sql(*kind) {
                Some(sql) => {
                    let dir = self.paths.app_dir(*kind, ver);
                    let ini = mysql::ini_path(sql, &self.paths.data_ver(*kind, ver));
                    let (ok, text) = output(&mut mysql::check_command(sql, &dir, &ini))?;
                    // MariaDB validates through `--help --verbose`, which prints every option.
                    (ok, if ok && text.len() > 400 { String::new() } else { text })
                }
                // Templated services have no dry run; the service itself reports on restart.
                None => (true, String::from("saved; restart the service to apply")),
            },
        };
        if ok {
            Ok(if text.is_empty() { String::from("configuration OK") } else { text })
        } else {
            Err(text)
        }
    }

    fn service_running(&self, restart: &Restart) -> bool {
        match restart {
            Restart::Web(kind) => self.sup.is_running(kind.slug()),
            Restart::Php(ver) => self.version_running(Kind::Php, ver),
            Restart::Service(kind, ver) => self.version_running(*kind, ver),
        }
    }

    fn restart_service(&mut self, restart: &Restart) -> Result<(), String> {
        match restart {
            Restart::Web(Kind::Nginx) => {
                self.stop_nginx();
                self.start_nginx()
            }
            Restart::Web(Kind::Frankenphp) => {
                self.stop_frankenphp();
                self.start_frankenphp()
            }
            Restart::Web(_) => {
                self.sup.stop("apache", None, std::time::Duration::from_secs(3));
                self.start_apache()
            }
            Restart::Php(ver) => {
                self.stop_engine(Kind::Php, ver);
                self.start_web()
            }
            Restart::Service(kind, ver) => {
                self.stop_engine(*kind, ver);
                self.start_engine(*kind, ver)
            }
        }
    }

    /// Saves the open config file, then runs its validator. Ok(message) or Err(message).
    fn save_detail(&mut self) {
        let Some(mut d) = self.detail.take() else { return };
        if let Some(file) = d.current().cloned() {
            d.notice = Some(match save_text(&file.path, &d.text, d.crlf) {
                Err(e) => (false, e),
                Ok(()) => {
                    d.original = d.text.clone();
                    match file.restart.as_ref().map(|r| self.validate(r)) {
                        None => (true, String::from("saved")),
                        Some(Ok(text)) => (true, format!("saved\n{text}")),
                        Some(Err(text)) => {
                            d.can_restore = bak_path(&file.path).is_file();
                            (false, format!("saved, but the check failed:\n{text}"))
                        }
                    }
                }
            });
        }
        self.detail = Some(d);
    }

    pub(super) fn show_detail(&mut self, ui: &mut Ui, p: &Palette) {
        let Some(mut d) = self.detail.take() else { return };
        let mut back = false;
        ui.horizontal(|ui| {
            if ghost_button(ui, "Back", Icon::ArrowLeft, p).clicked() {
                back = true;
            }
            ui.label(
                RichText::new(format!("Environment › {} › {}", d.kind.label(), d.ver))
                    .color(p.text)
                    .font(crate::ui::theme::bold(13.0)),
            );
        });
        ui.add_space(10.0);
        if super::dbtools::has_tools(d.kind) {
            self.db_tools(ui, p, d.kind, &d.ver);
            ui.add_space(10.0);
        }
        if back {
            if d.dirty() {
                d.leave = Some(Leave::Back);
            } else {
                return;
            }
        }
        if let Some(leave) = &d.leave {
            let mut choice = None;
            ui.horizontal(|ui| {
                badge(ui, "Unsaved", p.warning_fill, p);
                ui.label(RichText::new("Unsaved changes will be lost.").color(p.text).size(11.0));
                if action_button(ui, "Discard", Icon::Trash, true, p, true).clicked() {
                    choice = Some(true);
                }
                if ghost_button(ui, "Keep editing", Icon::Close, p).clicked() {
                    choice = Some(false);
                }
            });
            match (choice, leave) {
                (Some(true), Leave::Back) => return,
                (Some(true), Leave::Select(i)) => {
                    let i = *i;
                    d.leave = None;
                    d.select(i);
                }
                (Some(false), _) => d.leave = None,
                _ => {}
            }
        }

        if d.files.is_empty() {
            let dir = self.paths.app_dir(d.kind, &d.ver);
            card(ui, p, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(format!("{} {}", d.kind.label(), d.ver)).color(p.text).font(crate::ui::theme::bold(12.0)));
                ui.label(RichText::new(dir.display().to_string()).color(p.muted).size(11.0));
                if !d.info.is_empty() {
                    ui.add_space(6.0);
                    ui.label(RichText::new(&d.info).font(FontId::monospace(11.0)).color(p.text));
                }
                ui.add_space(8.0);
                if ghost_button(ui, "Open folder", Icon::Folder, p).clicked() {
                    if let Err(e) = open_path(&dir) {
                        self.last_error = Some(e);
                    }
                }
            });
            self.detail = Some(d);
            return;
        }

        let mut save = false;
        if d.editing() {
            let (s, f) = ui.input_mut(|i| {
                (
                    i.consume_key(egui::Modifiers::COMMAND, egui::Key::S),
                    i.consume_key(egui::Modifiers::COMMAND, egui::Key::F),
                )
            });
            save = s;
            if f {
                d.search_open = !d.search_open;
            }
        }
        let mut pick = None;
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(egui::vec2(230.0, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                card(ui, p, |ui| {
                    ui.set_width(ui.available_width());
                    for (i, f) in d.files.iter().enumerate() {
                        let tag = match f.role {
                            Role::Generated => " (generated)",
                            Role::Log => " (log)",
                            Role::Config | Role::Extensions | Role::Loaded | Role::Xdebug => "",
                        };
                        let text = RichText::new(format!("{}{tag}", f.label)).size(11.0).color(match f.role {
                            Role::Log => p.muted,
                            Role::Generated => p.faint,
                            _ => p.text,
                        });
                        if ui.selectable_label(d.sel == Some(i), text).clicked() && d.sel != Some(i) {
                            pick = Some(i);
                        }
                    }
                });
            });
            // Frames inherit the parent's layout; without this the body would lay out sideways.
            ui.vertical(|ui| {
                card(ui, p, |ui| {
                    ui.set_width(ui.available_width());
                    self.detail_body(ui, p, &mut d, &mut save);
                });
            });
        });
        if let Some(i) = pick {
            if d.dirty() {
                d.leave = Some(Leave::Select(i));
            } else {
                d.select(i);
            }
        }
        self.detail = Some(d);
        if save {
            self.save_detail();
        }
    }

    fn detail_body(&mut self, ui: &mut Ui, p: &Palette, d: &mut Detail, save: &mut bool) {
        let Some(file) = d.current().cloned() else { return };
        ui.label(RichText::new(file.path.display().to_string()).color(p.muted).size(10.5));
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if !matches!(file.role, Role::Extensions | Role::Loaded | Role::Xdebug) {
                if ghost_button(ui, "Open in external editor", Icon::External, p).clicked() {
                    if let Err(e) = open_path(&file.path) {
                        self.last_error = Some(e);
                    }
                }
            }
            if ghost_button(ui, "Open folder", Icon::Folder, p).clicked() {
                if let Some(dir) = file.path.parent() {
                    if let Err(e) = open_path(dir) {
                        self.last_error = Some(e);
                    }
                }
            }
        });
        ui.add_space(6.0);
        if let Some(e) = &d.load_error {
            ui.label(RichText::new(e).color(p.danger).size(11.0));
            return;
        }
        match file.role {
            Role::Generated => {
                ui.label(RichText::new("Generated by glint — edits are overwritten.").color(p.warning).size(11.0));
                let mut view = d.text.as_str();
                ui.add(egui::TextEdit::multiline(&mut view).font(FontId::monospace(11.5)).desired_width(f32::INFINITY).desired_rows(24));
            }
            Role::Log => {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut d.follow, "Follow");
                    if ghost_button(ui, "Clear view", Icon::Close, p).clicked() {
                        d.log_from = file_len(&file.path);
                        d.log_at = 0.0;
                    }
                });
                let now = ui.input(|i| i.time);
                if d.log_at == 0.0 || (d.follow && now - d.log_at >= 1.0) {
                    d.log_text = tail(&file.path, 500, d.log_from);
                    d.log_at = now;
                }
                if d.follow {
                    ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
                }
                egui::ScrollArea::vertical().max_height(480.0).stick_to_bottom(d.follow).show(ui, |ui| {
                    let mut view = d.log_text.as_str();
                    ui.add(egui::TextEdit::multiline(&mut view).font(FontId::monospace(11.0)).desired_width(f32::INFINITY));
                });
            }
            Role::Extensions => {
                let ver = d.ver.clone();
                self.extensions_list(ui, p, &file.path, &ver);
            }
            Role::Config => self.config_editor(ui, p, d, &file, save),
            Role::Xdebug => {
                let ver = d.ver.clone();
                self.xdebug_panel(ui, p, &ver, &mut d.xdebug);
            }
            Role::Loaded => {
                let php = frankenphp::embedded_php(&file.path, &self.paths).unwrap_or_else(|| String::from("?"));
                ui.label(
                    RichText::new(format!(
                        "PHP {php} is built into FrankenPHP (no php-cgi, no Swoole needed). Loaded with this php.ini; a site whose composer.json requires an extension missing here gets a warning in its form."
                    ))
                    .color(p.muted)
                    .size(10.5),
                );
                egui::ScrollArea::vertical().max_height(480.0).show(ui, |ui| {
                    for name in frankenphp::extensions(&file.path, &self.paths) {
                        ui.label(RichText::new(name).font(FontId::monospace(11.5)).color(p.text));
                    }
                });
            }
        }
    }

    fn extensions_list(&mut self, ui: &mut Ui, p: &Palette, ini: &Path, ver: &str) {
        let ext_dir = ini.with_file_name("ext");
        let text = match fs::read_to_string(ini) {
            Ok(text) => text,
            Err(e) => {
                ui.label(RichText::new(format!("Could not read php.ini: {e}")).color(p.danger).size(11.0));
                return;
            }
        };
        if let Some(dir) = ini.parent().filter(|d| phpini::is_static(d)) {
            // Static Linux/macOS builds: compiled-in extensions, listed read-only.
            ui.label(RichText::new("Built into this PHP build; they cannot be switched on or off here.").color(p.muted).size(10.5));
            egui::ScrollArea::vertical().max_height(480.0).show(ui, |ui| {
                for name in phpini::builtin_modules(dir) {
                    ui.add_enabled(false, egui::Checkbox::new(&mut true, format!("{name} (built-in)")));
                }
            });
            return;
        }
        let mut toggle = None;
        egui::ScrollArea::vertical().max_height(480.0).show(ui, |ui| {
            for (name, enabled) in phpini::extensions(&text) {
                if !ext_dir.join(format!("php_{name}.dll")).is_file() {
                    continue;
                }
                let mut on = enabled;
                if ui.checkbox(&mut on, &name).changed() {
                    toggle = Some((name, on));
                }
            }
        });
        let ver = ver.to_string();
        if let Some((name, on)) = toggle {
            match fs::write(ini, phpini::set_extension(&text, &name, on)) {
                Ok(()) if !self.restart.contains(&ver) => self.restart.push(ver.clone()),
                Ok(()) => {}
                Err(e) => self.last_error = Some(format!("Could not write php.ini: {e}")),
            }
        }
        if self.restart.contains(&ver) {
            ui.label(RichText::new("restart PHP to apply").color(p.warning).size(10.5));
        }
    }

    fn config_editor(&mut self, ui: &mut Ui, p: &Palette, d: &mut Detail, file: &FileSpec, save: &mut bool) {
        let id = egui::Id::new(("glint-detail-editor", &file.path));
        ui.horizontal(|ui| {
            if action_button(ui, "Save", Icon::Check, false, p, d.dirty()).clicked() {
                *save = true;
            }
            if ghost_button(ui, "Revert", Icon::Refresh, p).clicked() {
                d.text = d.original.clone();
            }
            if ghost_button(ui, "Find", Icon::Search, p).clicked() {
                d.search_open = !d.search_open;
            }
            if d.dirty() {
                badge(ui, "Unsaved", p.warning_fill, p);
            }
        });
        if d.search_open {
            ui.horizontal(|ui| {
                let field = ui.add(egui::TextEdit::singleline(&mut d.search).hint_text("find").desired_width(220.0));
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (ghost_button(ui, "Next", Icon::ArrowRight, p).clicked() || enter) && !d.search.is_empty() {
                    match find_from(&d.text, &d.search, d.search_from) {
                        Some((a, b)) => {
                            if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id) {
                                state.cursor.set_char_range(Some(egui::text::CCursorRange::two(
                                    egui::text::CCursor::new(a),
                                    egui::text::CCursor::new(b),
                                )));
                                state.store(ui.ctx(), id);
                            }
                            ui.memory_mut(|m| m.request_focus(id));
                            d.search_from = b;
                        }
                        None => d.search_from = 0,
                    }
                }
                let count = if d.search.is_empty() { 0 } else { d.text.matches(d.search.as_str()).count() };
                ui.label(RichText::new(format!("{count} matches")).color(p.faint).size(10.5));
            });
        }
        egui::ScrollArea::vertical().max_height(480.0).show(ui, |ui| {
            ui.add(
                egui::TextEdit::multiline(&mut d.text)
                    .id(id)
                    .code_editor()
                    .font(FontId::monospace(11.5))
                    .desired_width(f32::INFINITY)
                    .desired_rows(24),
            );
        });
        if let Some((ok, text)) = &d.notice {
            ui.add_space(6.0);
            ui.label(RichText::new(text).color(if *ok { p.success } else { p.danger }).size(11.0));
        }
        ui.horizontal(|ui| {
            if d.can_restore && action_button(ui, "Restore backup", Icon::Refresh, true, p, true).clicked() {
                d.notice = Some(match restore_backup(&file.path) {
                    Ok(()) => {
                        d.can_restore = false;
                        match load_text(&file.path) {
                            Ok((text, crlf)) => {
                                d.text = text.clone();
                                d.original = text;
                                d.crlf = crlf;
                            }
                            Err(e) => d.load_error = Some(e),
                        }
                        let check = file.restart.as_ref().map(|r| self.validate(r));
                        match check {
                            Some(Err(e)) => (false, format!("backup restored, check still fails:\n{e}")),
                            _ => (true, String::from("backup restored")),
                        }
                    }
                    Err(e) => (false, e),
                });
            }
            if let Some(restart) = &file.restart {
                if self.service_running(restart) && ghost_button(ui, "Restart service", Icon::Refresh, p).clicked() {
                    d.notice = Some(match self.restart_service(restart) {
                        Ok(()) => (true, String::from("restarted")),
                        Err(e) => (false, e),
                    });
                    if let Restart::Php(ver) = restart {
                        self.restart.retain(|v| v != ver);
                    }
                }
            }
        });
    }
}

/// Next match of `needle` at or after char index `from`, as char indices (wraps to the start).
fn find_from(text: &str, needle: &str, from: usize) -> Option<(usize, usize)> {
    let start_byte = text.char_indices().nth(from).map_or(text.len(), |(b, _)| b);
    let byte = text[start_byte..].find(needle).map(|b| b + start_byte).or_else(|| text.find(needle))?;
    let a = text[..byte].chars().count();
    Some((a, a + needle.chars().count()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Real run on the default data root (stack from `env::tests::real_stack` already installed):
    /// php.ini edit picked up after a pool restart, a broken custom.conf rejected by `httpd -t`
    /// and restored, and one Hurl request against the demo site.
    #[test]
    #[ignore]
    fn real_detail() {
        use super::super::super::config::Settings;
        let mut settings = Settings::default();
        settings.apache_http = 8081;
        settings.apache_https = 8444;
        settings.env_mysql = false;
        let mut env = EnvState::load(&settings);
        let site = std::env::temp_dir().join("glint-demo-site");
        fs::write(site.join("mem.php"), "<?php echo ini_get('memory_limit');").unwrap();
        fs::write(site.join("hello.php"), "<?php header('Content-Type: application/json'); echo json_encode(['name' => 'glint', 'items' => [1, 2, 3]]);").unwrap();
        fs::write(site.join(".htaccess"), "RewriteEngine On\nRewriteRule ^hello$ hello.php [L]\n").unwrap();
        env.start_stack().unwrap();
        let get = |path: &str| {
            let out = Command::new("curl").args(["-s", &format!("http://127.0.0.1:8081{path}")]).output().unwrap();
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        println!("memory_limit before: {}", get("/mem.php"));

        // php.ini through the detail view's save path.
        let php = env.active(Kind::Php).unwrap();
        env.detail = Some(Detail::new(Kind::Php, php.clone(), &env.paths, &[]));
        let original = env.detail.as_ref().unwrap().text.clone();
        env.detail.as_mut().unwrap().text = original.replace("memory_limit = 128M", "memory_limit = 345M");
        env.save_detail();
        println!("php.ini save: {:?}", env.detail.as_ref().unwrap().notice);
        env.restart_service(&Restart::Php(php.clone())).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(500));
        let after = get("/mem.php");
        println!("memory_limit after restart: {after}");
        env.detail.as_mut().unwrap().text = original;
        env.save_detail();
        env.restart_service(&Restart::Php(php)).unwrap();
        assert_eq!(after, "345M");

        // Apache custom.conf: good, then broken (rejected), then restore the backup.
        let apache = env.active(Kind::Apache).unwrap();
        let mut d = Detail::new(Kind::Apache, apache, &env.paths, &[]);
        d.select(0);
        assert_eq!(d.current().unwrap().label, "custom.conf");
        env.detail = Some(d);
        env.detail.as_mut().unwrap().text = String::from("# glint custom settings\n");
        env.save_detail();
        println!("custom.conf good: {:?}", env.detail.as_ref().unwrap().notice);
        env.detail.as_mut().unwrap().text = String::from("# glint custom settings\nThisIsNotADirective on\n");
        env.save_detail();
        let d = env.detail.as_ref().unwrap();
        println!("custom.conf broken: {:?} restore offered: {}", d.notice, d.can_restore);
        assert!(!d.notice.as_ref().unwrap().0 && d.can_restore);
        let path = d.current().unwrap().path.clone();
        restore_backup(&path).unwrap();
        let check = env.validate(&Restart::Web(Kind::Apache));
        println!("after restore: {check:?}");
        assert!(check.is_ok());

        // One request from the API Client page code (hurlpage's own live test) against this site.
        if let Some(hurl) = env.active_exe(Kind::Hurl) {
            let out = Command::new(std::env::current_exe().unwrap())
                .args(["--ignored", "--exact", "ui::hurlpage::tests::hurl_live", "--nocapture"])
                .env("GLINT_HURL_EXE", &hurl)
                .env("GLINT_HURL_URL", "http://127.0.0.1:8081")
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&out.stdout);
            println!("hurl_live: {}", text.lines().filter(|l| l.contains("test ")).collect::<Vec<_>>().join(" | "));
            assert!(out.status.success(), "{text}{}", String::from_utf8_lossy(&out.stderr));
        }
        env.stop_stack();
    }

    fn temp(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("glint-detail-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    // Windows paths and .cmd output: `\` is not a separator elsewhere.
    #[cfg(windows)]
    #[test]
    fn file_lists() {
        let paths = EnvPaths::new("D:\\g");
        let php = files_for(Kind::Php, "8.3.37", &paths, &[]);
        assert_eq!(php[0].role, Role::Config);
        assert!(php[0].path.ends_with("apps\\php-8.3.37\\php.ini"));
        assert!(php.iter().any(|f| f.role == Role::Extensions));
        assert!(php.iter().any(|f| f.path.ends_with("logs\\php-8.3.37-0.log")));
        let mysql = files_for(Kind::Mysql, "8.4.3", &paths, &[]);
        assert!(mysql.iter().all(|f| !f.path.to_string_lossy().contains("shutdown")));
        assert!(mysql.iter().any(|f| f.role == Role::Config && f.path.ends_with("data\\my-8.4.3.custom.ini")));
        let apache = files_for(Kind::Apache, "2.4.71", &paths, &[String::from("a.test")]);
        assert!(apache.iter().any(|f| f.role == Role::Generated && f.path.ends_with("conf\\apache\\httpd.conf")));
        assert!(apache.iter().any(|f| f.role == Role::Config && f.path.ends_with("vhosts\\custom\\a.test.conf")));
        assert!(files_for(Kind::Hurl, "8.1.0", &paths, &[]).is_empty());
    }

    #[test]
    fn save_keeps_crlf_and_backup() {
        let dir = temp("save");
        let file = dir.join("php.ini");
        fs::write(&file, "a=1\r\nb=2\r\n").unwrap();
        let (text, crlf) = load_text(&file).unwrap();
        assert_eq!(text, "a=1\nb=2\n");
        assert!(crlf);
        save_text(&file, "a=1\nb=3\n", crlf).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "a=1\r\nb=3\r\n");
        assert_eq!(fs::read_to_string(bak_path(&file)).unwrap(), "a=1\r\nb=2\r\n");
        assert!(!dir.join("php.ini.tmp").exists());
        restore_backup(&file).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "a=1\r\nb=2\r\n");
        let lf = dir.join("lf.conf");
        fs::write(&lf, "x\n").unwrap();
        let (text, crlf) = load_text(&lf).unwrap();
        save_text(&lf, &(text + "y\n"), crlf).unwrap();
        assert_eq!(fs::read_to_string(&lf).unwrap(), "x\ny\n");
        fs::write(dir.join("bin"), [0u8, 1, 2]).unwrap();
        assert!(load_text(&dir.join("bin")).is_err());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn search_wraps() {
        assert_eq!(find_from("añb ab", "ab", 0), Some((4, 6)));
        assert_eq!(find_from("ab ab", "ab", 1), Some((3, 5)));
        assert_eq!(find_from("ab ab", "ab", 5), Some((0, 2)));
        assert_eq!(find_from("ab", "x", 0), None);
    }
}
