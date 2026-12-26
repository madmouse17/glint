//! The Environment page: stack card, ports, the install picker, one detailed card per
//! installed engine and the catalogue of everything else. All of it iterates the engine table.

use eframe::egui::{self, RichText, Ui};

use super::super::config::Settings;
use super::super::icons::Icon;
use super::super::theme::{bold, Glass, Palette};
use super::super::{action_button, badge, card, card_title, empty_hint, ghost_button, open_path};
use super::catalog::{self, Release};
use super::engines::{self, Engine, Group, Run, Trust, ENGINES};
use super::paths::Kind;
use super::svc::SqlJob;
use super::{detail, php_first_port, EnvState, Job, Picker};

pub(super) enum Action {
    Install(Release),
    AskUninstall(Kind, String),
    Uninstall(Kind, String),
    CancelConfirm,
    OpenDetail(Kind, String),
    SetActive(Kind, String),
    SetupOpen(Option<(Kind, String)>),
    Setup(Kind, String),
    Start(Kind, String),
    Stop(Kind, String),
    OpenPicker(Kind),
    OpenUrl(String),
    PhpIni(Kind),
    CancelInstall,
    /// Web server (`true`) or database server of new sites and projects; "" = Auto.
    Pref(bool, &'static str),
}

const DEFAULT_TIP: &str = "The default version runs the php, node, … commands on PATH (glint's shims, which switch at once), \
starts with the stack, and is the PHP of new sites.";

/// A combo over the installed versions; picking one makes it the default.
fn default_combo(ui: &mut Ui, id: &str, kind: Kind, versions: &[String], active: Option<&str>, prefix: &str, actions: &mut Vec<Action>) {
    let current = active.unwrap_or_default();
    egui::ComboBox::from_id_salt((id, kind.slug()))
        .selected_text(format!("{prefix}{current}"))
        .show_ui(ui, |ui| {
            for ver in versions {
                if ui.selectable_label(ver == current, ver).clicked() && ver != current {
                    actions.push(Action::SetActive(kind, ver.clone()));
                }
            }
        })
        .response
        .on_hover_text(format!("{DEFAULT_TIP}\n{}: {}.", kind.label(), super::default_note(kind)));
}

/// "Auto (…)" plus one entry per server; a pick saves the preference.
fn pref_combo(ui: &mut Ui, web: bool, chosen: &str, auto: &str, kinds: &[Kind], actions: &mut Vec<Action>) {
    let selected = kinds.iter().find(|k| k.slug() == chosen).map_or_else(|| format!("Auto ({auto})"), |k| k.label().to_string());
    egui::ComboBox::from_id_salt(("default-pref", web)).selected_text(selected).show_ui(ui, |ui| {
        if ui.selectable_label(chosen.is_empty(), format!("Auto ({auto})")).clicked() {
            actions.push(Action::Pref(web, ""));
        }
        for kind in kinds {
            if ui.selectable_label(kind.slug() == chosen, kind.label()).clicked() {
                actions.push(Action::Pref(web, kind.slug()));
            }
        }
    });
}

/// What a card shows for one installed version.
struct Row {
    ver: String,
    state: &'static str,
    ports: String,
}

/// Inner margin of the search and filter fields.
const FIELD: egui::Margin = egui::Margin::symmetric(8, 5);

fn muted(ui: &mut Ui, p: &Palette, text: impl Into<String>) {
    ui.label(RichText::new(text).color(p.faint).size(10.5));
}

/// "community build" and "not available" as text pills.
fn warn(ui: &mut Ui, p: &Palette, text: impl Into<String>) {
    ui.label(RichText::new(text.into()).color(p.warning).size(11.0));
}

fn source_pills(ui: &mut Ui, p: &Palette, engine: &Engine) {
    match engine.source() {
        None => {
            badge(ui, "Not available on this OS yet", p.idle_fill, p);
        }
        Some(source) if source.trust == Trust::Community => {
            let pill = badge(ui, "Community build", p.warning_fill, p);
            if !source.note.is_empty() {
                pill.on_hover_text(source.note);
            }
        }
        Some(_) => {}
    }
}

/// Where the downloads come from, for the picker's subtitle.
fn source_line(engine: &Engine) -> String {
    let Some(source) = engine.source() else {
        return String::from("No build for this OS yet; install from a file instead.");
    };
    let url = if source.url.is_empty() { source.pins.first().map_or("", |p| p.url) } else { source.url };
    let host = url.split('/').nth(2).unwrap_or("");
    let who = match source.trust {
        Trust::Official => "official build",
        Trust::Community => "community build",
    };
    let mut line = format!("{who} from {host}");
    if !source.note.is_empty() {
        line.push_str(&format!(" — {}", source.note));
    }
    if !source.mirrors.is_empty() {
        line.push_str(&format!(" (+{} fallback)", source.mirrors.len()));
    }
    line
}

fn age(at: u64) -> String {
    let secs = catalog::now().saturating_sub(at);
    match secs {
        0..=119 => String::from("just now"),
        120..=7199 => format!("{} min ago", secs / 60),
        7200..=172_799 => format!("{} h ago", secs / 3600),
        _ => format!("{} days ago", secs / 86_400),
    }
}

impl EnvState {
    pub fn show_environment(&mut self, ui: &mut Ui, p: &Palette, settings: &mut Settings) {
        let p = *p;
        if self.detail.is_some() {
            self.show_error(ui, &p);
            self.show_detail(ui, &p);
            return;
        }
        let running = self.stack_running();
        let any_installed = self.installed_count() > 0;
        card(ui, &p, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| card_title(ui, "Stack", "Web servers, PHP pools for saved sites, databases and services", &p));
                super::stack_badge(ui, running, &p);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ghost_button(ui, "Stop stack", Icon::Close, &p).clicked() {
                        self.stop_stack();
                    }
                    if action_button(ui, "Start stack", Icon::Play, !running, &p, true).clicked() {
                        match self.start_stack() {
                            Ok(()) => self.last_error = None,
                            Err(e) => self.last_error = Some(e),
                        }
                    }
                    if ghost_button(ui, "Terminal", Icon::Terminal, &p).clicked() {
                        if let Err(e) = super::super::spawn_terminal(&self.paths.root, &self.tool_path(None), &self.tool_env()) {
                            self.last_error = Some(e);
                        }
                    }
                    if self.wizard.is_none() && ghost_button(ui, "Import", Icon::Download, &p).clicked() {
                        self.open_import();
                    }
                });
            });
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                let mut autostart = self.autostart;
                if ui.checkbox(&mut autostart, "Start on launch").changed() {
                    settings.env_autostart = autostart;
                    match settings.save() {
                        Ok(()) => self.autostart = autostart,
                        Err(e) => {
                            settings.env_autostart = self.autostart;
                            self.last_error = Some(e);
                        }
                    }
                }
                // One "joins the stack" checkbox per installed service.
                let mut labelled = false;
                for engine in ENGINES {
                    let Some(slug) = engine.toggle() else { continue };
                    if !self.is_installed(engine.kind) {
                        continue;
                    }
                    if !labelled {
                        ui.add_space(10.0);
                        ui.label(RichText::new("Start and Stop include:").color(p.muted).size(11.0));
                        labelled = true;
                    }
                    let before = self.uses(slug);
                    let mut on = before;
                    if ui.checkbox(&mut on, engine.label).on_hover_text("Unticked: this service stays as it is when the stack starts or stops").changed() {
                        settings.set_use(slug, on);
                        match settings.save() {
                            Ok(()) => {
                                self.uses.insert(slug, on);
                            }
                            Err(e) => {
                                settings.set_use(slug, before);
                                self.last_error = Some(e);
                            }
                        }
                    }
                }
            });
        });
        ui.add_space(12.0);
        let mut actions = Vec::new();
        if any_installed {
            self.defaults_card(ui, &p, &mut actions);
            ui.add_space(12.0);
        }
        self.show_wizard(ui, &p);
        let dropped = ui.ctx().input(|i| i.raw.dropped_files.clone());
        if let Some(path) = dropped.iter().map(|f| f.path().to_path_buf()).find(|p| !p.as_os_str().is_empty()) {
            self.install_local(path);
        }
        if any_installed {
            ui.horizontal(|ui| {
                ui.add_space(4.0);
                muted(ui, &p, "Jump to");
                for name in ["Installed", "Command line", "Catalogue"] {
                    let link = egui::Label::new(RichText::new(name).color(p.accent_text).font(bold(11.5)).underline()).sense(egui::Sense::click());
                    if ui.add(link).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        self.jump = Some(name);
                    }
                }
            });
            ui.add_space(8.0);
        }
        self.file_form_card(ui, &p);
        self.show_error(ui, &p);
        self.show_notice(ui, &p);

        if let Some((rel, _)) = &self.size_rx {
            muted(ui, &p, format!("reading the download size of {} {}…", rel.kind.label(), rel.version));
            ui.add_space(8.0);
        }
        if let Some((rel, bytes)) = self.big.clone() {
            p.banner(p.warning_fill).show_glass(ui, &p, |ui| {
                ui.horizontal(|ui| {
                    let text = format!(
                        "{} {} is a {} download and needs about {} of free space.",
                        rel.kind.label(),
                        rel.version,
                        super::fetch::human_size(bytes),
                        super::fetch::human_size(bytes.saturating_mul(3))
                    );
                    ui.label(RichText::new(text).color(p.text).size(11.0));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ghost_button(ui, "Cancel", Icon::Close, &p).clicked() {
                            self.big = None;
                        }
                        if action_button(ui, "Download", Icon::Download, false, &p, true).clicked() {
                            self.big = None;
                            match self.start_install(rel.clone()) {
                                Ok(()) => self.picker = None,
                                Err(e) => self.last_error = Some(e),
                            }
                        }
                    });
                });
            });
            ui.add_space(10.0);
        }
        self.anchor(ui, "picker");
        self.picker_card(ui, &p, &mut actions);
        if !any_installed {
            empty_hint(ui, Icon::Download, "Nothing installed yet", "Pick what you need from the catalogue below. glint installs nothing on its own.", &p);
            ui.add_space(12.0);
        }
        if any_installed {
            self.anchor(ui, "Installed");
            // The card closure reads `self` for every row, so the password draft is lent to it.
            let mut sql_pw = std::mem::take(&mut self.sql_pw);
            let mut jumped = false;
            card(ui, &p, |ui| {
                ui.set_width(ui.available_width());
                card_title(ui, "Installed", "Click a version for its config files and logs", &p);
                for group in Group::ALL {
                    let mut first = true;
                    for engine in ENGINES.iter().filter(|e| e.group == group) {
                        let installed = self.versions(engine.kind);
                        if installed.is_empty() {
                            continue;
                        }
                        if first {
                            ui.add_space(12.0);
                            ui.label(RichText::new(group.label().to_uppercase()).color(p.muted).font(bold(10.0)));
                            ui.add_space(2.0);
                        } else {
                            ui.separator();
                        }
                        first = false;
                        // An engine name clicked on the Defaults card scrolls to its block.
                        if self.jump == Some(engine.label) {
                            ui.scroll_to_cursor(Some(egui::Align::TOP));
                            jumped = true;
                        }
                        let rows: Vec<Row> = installed
                            .iter()
                            .map(|ver| Row { ver: ver.clone(), state: self.svc_state(engine.kind, ver), ports: self.ports_text(engine, ver) })
                            .collect();
                        let view = CardView {
                            active: self.active(engine.kind),
                            rows,
                            busy: self.sql_job.as_ref(),
                            setup_open: self.setup_open.as_ref(),
                            job: self.job.as_ref(),
                            confirm: self.confirm.as_ref(),
                            notes: self.shim_notes(engine.kind),
                            restart: &self.restart,
                            open: self.open_url(engine.kind),
                            php_ready: self.is_installed(Kind::Php),
                        };
                        engine_block(ui, &p, engine, &view, &mut sql_pw, &mut actions);
                    }
                }
            });
            self.sql_pw = sql_pw;
            if jumped {
                self.jump = None;
            }
            ui.add_space(12.0);
            self.anchor(ui, "Command line");
            self.path_card(ui, &p);
            ui.add_space(12.0);
        }
        self.anchor(ui, "Catalogue");
        self.catalogue(ui, &p, &mut actions);

        for action in actions {
            self.act(action, settings);
        }
    }

    /// Runs one click of the page, after the frame that drew it.
    pub(super) fn act(&mut self, action: Action, settings: &mut Settings) {
        match action {
            Action::SetActive(kind, ver) => {
                let text = format!("{} {ver} is the default now: {}.", kind.label(), super::default_note(kind));
                match self.set_active(kind, ver, settings) {
                    Ok(()) => self.notice = Some(text),
                    Err(e) => self.last_error = Some(e),
                }
            }
            Action::Pref(web, slug) => {
                if let Err(e) = self.set_pref(web, slug, settings) {
                    self.last_error = Some(e);
                }
            }
            Action::SetupOpen(target) => {
                self.sql_pw.clear();
                self.setup_open = target;
            }
            Action::Setup(kind, ver) => {
                if let Err(e) = self.begin_sql_setup(kind, ver) {
                    self.last_error = Some(e);
                }
            }
            Action::Start(kind, ver) => match self.start_engine(kind, &ver) {
                Ok(()) => self.last_error = None,
                Err(e) => self.last_error = Some(e),
            },
            Action::Stop(kind, ver) => self.stop_engine(kind, &ver),
            Action::Install(rel) => match self.request_release(rel) {
                Ok(()) => {
                    self.confirm = None;
                    self.picker = None;
                }
                Err(e) => self.last_error = Some(e),
            },
            Action::CancelInstall => self.cancel_install(),
            Action::AskUninstall(kind, ver) => self.confirm = Some((kind, ver)),
            Action::CancelConfirm => self.confirm = None,
            Action::Uninstall(kind, ver) => {
                self.confirm = None;
                if self.version_running(kind, &ver) {
                    self.last_error = Some(format!("Stop {} {ver} before uninstalling it", kind.label()));
                    return;
                }
                match super::fetch::uninstall(&self.paths, kind, &ver) {
                    Ok(()) => {
                        self.restart.retain(|v| v != &ver);
                        self.refresh();
                    }
                    Err(e) => self.last_error = Some(e),
                }
            }
            Action::OpenDetail(kind, ver) => {
                let hosts = self.hosts_of(kind);
                self.detail = Some(detail::Detail::new(kind, ver, &self.paths, &hosts));
            }
            Action::OpenPicker(kind) => {
                self.picker = Some(Picker { kind, filter: String::new(), typed: String::new() });
                self.ensure_index(kind, false);
                self.jump = Some("picker");
            }
            Action::OpenUrl(url) => {
                if let Err(e) = open_path(std::path::Path::new(&url)) {
                    self.last_error = Some(e);
                }
            }
            Action::PhpIni(kind) => match self.apply_php_ini(kind) {
                Ok(text) => {
                    self.last_error = None;
                    self.notice = Some(text);
                }
                Err(e) => self.last_error = Some(e),
            },
        }
    }

    /// One line per installed engine with its default version, then the servers of new sites
    /// and projects, and whether terminals reach the shims at all.
    fn defaults_card(&mut self, ui: &mut Ui, p: &Palette, actions: &mut Vec<Action>) {
        card(ui, p, |ui| {
            ui.set_width(ui.available_width());
            card_title(ui, "Defaults", "The version each command on PATH, service and new site uses", p);
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| match self.on_path {
                Some(true) => {
                    badge(ui, "Shims on PATH", p.success_fill, p);
                    muted(ui, p, "php, node and the rest in a new terminal run these versions");
                }
                Some(false) => {
                    badge(ui, "Shims not on PATH", p.warning_fill, p);
                    muted(ui, p, "terminals outside glint run other copies; the glint Terminal and the stack still use these. Fix it under");
                    let link = egui::Label::new(RichText::new("Command line").color(p.accent_text).font(bold(11.0)).underline()).sense(egui::Sense::click());
                    if ui.add(link).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        self.jump = Some("Command line");
                    }
                }
                None => muted(ui, p, "checking whether the shims are on PATH…"),
            });
            ui.add_space(6.0);
            egui::Grid::new("env-defaults").num_columns(3).spacing([18.0, 6.0]).show(ui, |ui| {
                for engine in ENGINES {
                    let versions = self.versions(engine.kind);
                    if versions.is_empty() {
                        continue;
                    }
                    let name = egui::Label::new(RichText::new(engine.label).color(p.accent_text).font(bold(11.5)).underline()).sense(egui::Sense::click());
                    if ui.add(name).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Show its card").clicked() {
                        self.jump = Some(engine.label);
                    }
                    let active = self.active(engine.kind);
                    if engine.multi && versions.len() > 1 {
                        default_combo(ui, "defaults", engine.kind, &versions, active.as_deref(), "", actions);
                    } else {
                        ui.label(RichText::new(active.unwrap_or_default()).color(p.text).size(11.5)).on_hover_text(DEFAULT_TIP);
                    }
                    muted(ui, p, super::default_note(engine.kind));
                    ui.end_row();
                }
                let webs = [Kind::Apache, Kind::Nginx, Kind::Frankenphp];
                let auto = super::pick_web("", |k| self.is_installed(k)).label();
                ui.label(RichText::new("New sites").color(p.text).font(bold(11.5)));
                pref_combo(ui, true, &self.pref_web, auto, &webs, actions);
                match webs.into_iter().find(|k| k.slug() == self.pref_web) {
                    Some(k) if !self.is_installed(k) => warn(ui, p, format!("{} is not installed: new sites use Auto ({auto})", k.label())),
                    _ => muted(ui, p, "web server of sites added from now on"),
                }
                ui.end_row();
                let dbs = [Kind::Mysql, Kind::Mariadb, Kind::Postgres];
                let running = self.project_db_server().map(|(k, _)| k.label());
                let auto = running.unwrap_or("the running MySQL, MariaDB or PostgreSQL");
                ui.label(RichText::new("New projects' database").color(p.text).font(bold(11.5)));
                pref_combo(ui, false, &self.pref_db, auto, &dbs, actions);
                match dbs.into_iter().find(|k| k.slug() == self.pref_db) {
                    Some(k) if !self.is_installed(k) => warn(ui, p, format!("{} is not installed: new projects use Auto", k.label())),
                    _ => muted(ui, p, "where New project creates a Laravel database (the server must run)"),
                }
                ui.end_row();
            });
        });
    }

    /// "port 3307" or "ports 9940-9943" for a card row.
    fn ports_text(&self, engine: &Engine, ver: &str) -> String {
        if matches!(engine.run, Run::PhpPool) {
            let first = php_first_port(ver, self.port(engines::PHP_BASE));
            return format!("ports {first}-{}", first + 3);
        }
        let list: Vec<String> = engine.ports.iter().map(|port| self.port(port.key).to_string()).collect();
        let ports = match list.len() {
            0 => String::new(),
            1 => format!("port {}", list[0]),
            _ => format!("ports {}", list.join(", ")),
        };
        // FrankenPHP: the PHP it embeds, read once from `frankenphp version`.
        match matches!(engine.run, Run::Frankenphp).then(|| super::frankenphp::embedded_php(&self.paths.app_dir(engine.kind, ver), &self.paths)).flatten() {
            Some(php) => format!("{ports} · PHP {php} built in"),
            None => ports,
        }
    }

    /// The hosts a web server's detail view lists; other kinds list none.
    fn hosts_of(&self, kind: Kind) -> Vec<String> {
        self.sites.iter().filter(|s| s.web.kind() == kind).map(|s| s.host.clone()).collect()
    }

    /// Scrolls the page here when a "Jump to" link (or a freshly opened picker) asked for it.
    fn anchor(&mut self, ui: &mut Ui, name: &str) {
        if self.jump == Some(name) {
            ui.scroll_to_cursor(Some(egui::Align::TOP));
            self.jump = None;
        }
    }

    /// The Ports page: every installed service's ports, and the ports other programs hold.
    pub fn show_ports(&mut self, ui: &mut Ui, p: &Palette, settings: &mut Settings) {
        let shown: Vec<bool> = engines::ports().map(|(engine, _)| self.is_installed(engine.kind)).collect();
        if !shown.contains(&true) {
            card(ui, p, |ui| {
                ui.set_width(ui.available_width());
                empty_hint(ui, Icon::Globe, "No services installed", "Install Apache, MySQL or another service in Environment; its ports show here.", p);
            });
            return;
        }
        self.ports_card(ui, p, settings, &shown);
        self.port_conflicts(ui, p);
    }

    /// Doctor's port rows: what holds a glint port, found in the background.
    fn port_conflicts(&mut self, ui: &mut Ui, p: &Palette) {
        if !self.doctor_ran() {
            self.run_doctor();
        }
        self.poll_doctor(ui.ctx());
        let busy = self.doctor_busy();
        let not_installed: Vec<u16> = engines::ports().filter(|(engine, _)| !self.is_installed(engine.kind)).map(|(_, port)| self.port(port.key)).collect();
        let mut rerun = false;
        card(ui, p, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| card_title(ui, "In use", "Programs outside glint that hold one of these ports", p));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    rerun = ghost_button(ui, if busy { "Checking…" } else { "Check again" }, Icon::Refresh, p).clicked() && !busy;
                });
            });
            ui.add_space(8.0);
            let rows: Vec<_> = self.doctor.checks.iter().filter(|c| c.title.starts_with("Port") || c.title.ends_with("ports free or used by glint")).collect();
            // A service that is not installed has no port field above: its row is one quiet line.
            let (rows, later): (Vec<_>, Vec<_>) = rows.into_iter().partition(|c| !not_installed.iter().any(|port| c.title.starts_with(&format!("Port {port} ("))));
            for c in rows {
                let fill = match c.level {
                    super::doctor::Level::Pass => p.success_fill,
                    super::doctor::Level::Warn => p.warning_fill,
                    super::doctor::Level::Fail => p.danger_fill,
                    super::doctor::Level::Info => p.idle_fill,
                };
                ui.horizontal_wrapped(|ui| {
                    badge(ui, if c.level == super::doctor::Level::Pass { "OK" } else { "Busy" }, fill, p);
                    ui.label(RichText::new(&c.title).color(p.text).size(11.5));
                });
                if c.level != super::doctor::Level::Pass {
                    muted(ui, p, "Stop that program, or give glint's service another port above.");
                }
                ui.add_space(4.0);
            }
            if !later.is_empty() {
                let list: Vec<String> = later.iter().filter_map(|c| c.title.split_once(')').map(|(head, _)| format!("{})", head.trim_start_matches("Port ")))).collect();
                muted(ui, p, format!("Also taken, for services you have not installed: {}. Their port fields show here once they are installed.", list.join(", ")));
            }
        });
        if rerun {
            self.run_doctor_again();
        }
    }

    fn ports_card(&mut self, ui: &mut Ui, p: &Palette, settings: &mut Settings, shown: &[bool]) {
        let current = self.current_ports();
        card(ui, p, |ui| {
            ui.set_width(ui.available_width());
            card_title(ui, "Ports", "Listening on 127.0.0.1 only; every port must differ from all others", p);
            // Where the eye lands: nothing changes until Save ports, and nothing saves on its own.
            if self.port_draft != current {
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    badge(ui, "Unsaved changes", p.warning_fill, p);
                    if action_button(ui, "Save ports", Icon::Check, true, p, true).clicked() {
                        match self.save_ports(settings) {
                            Ok(()) => self.last_error = None,
                            Err(e) => self.last_error = Some(e),
                        }
                    }
                    if ghost_button(ui, "Revert", Icon::Close, p).clicked() {
                        self.port_draft = current.clone();
                    }
                });
            }
            ui.add_space(8.0);
            let pairs = (ui.available_width() / 200.0).floor().max(1.0) as usize;
            egui::Grid::new("env-ports").num_columns(pairs * 2).spacing([10.0, 8.0]).show(ui, |ui| {
                let mut in_row = 0;
                for (i, (_, port)) in engines::ports().enumerate() {
                    if !shown[i] {
                        continue;
                    }
                    let changed = self.port_draft[i] != current[i];
                    ui.label(RichText::new(port.label).color(if changed { p.text } else { p.muted }).size(11.0));
                    ui.horizontal(|ui| {
                        if changed {
                            ui.visuals_mut().widgets.inactive.bg_stroke = egui::Stroke::new(2.0, p.accent);
                        }
                        let field = ui.add(egui::DragValue::new(&mut self.port_draft[i]).range(1..=65535));
                        let (dot, _) = ui.allocate_exact_size(egui::vec2(14.0, 8.0), egui::Sense::hover());
                        if changed {
                            ui.painter().circle_filled(dot.center(), 3.5, p.accent);
                            field.on_hover_text(format!("Saved: {}", current[i]));
                        }
                    });
                    in_row += 1;
                    if in_row % pairs == 0 {
                        ui.end_row();
                    }
                }
            });
            // Apache on 80/443 gives addresses without a port (http://site.test), like Laragon.
            let http = engines::ports().position(|(_, port)| port.key == "apache_http");
            let https = engines::ports().position(|(_, port)| port.key == "apache_https");
            if let (Some(h), Some(s)) = (http, https) {
                if shown[h] && (self.port_draft[h], self.port_draft[s]) != (80, 443) {
                    ui.add_space(6.0);
                    if ghost_button(ui, "Apache on 80 and 443", Icon::Globe, p)
                        .on_hover_text("Sites open without a port in the address (http://site.test). On Linux, ports below 1024 need extra permission.")
                        .clicked()
                    {
                        self.port_draft[h] = 80;
                        self.port_draft[s] = 443;
                    }
                }
            }
            if let Some(e) = &self.last_error {
                ui.add_space(6.0);
                ui.label(RichText::new(e).color(p.danger).size(11.0));
            }
            if self.ports_restart {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Running services still use the old ports.").color(p.warning).size(11.0));
                    if action_button(ui, "Restart now", Icon::Refresh, false, p, true).clicked() {
                        self.ports_restart = false;
                        match self.restart_running() {
                            Ok(()) => self.last_error = None,
                            Err(e) => self.last_error = Some(e),
                        }
                    }
                    if ghost_button(ui, "Later", Icon::Close, p).clicked() {
                        self.ports_restart = false;
                    }
                });
            }
        });
        ui.add_space(12.0);
    }

    /// Every version the source offers, grouped by series, with a filter and an exact-version box.
    fn picker_card(&mut self, ui: &mut Ui, p: &Palette, actions: &mut Vec<Action>) {
        let Some(mut picker) = self.picker.take() else { return };
        let engine = engines::get(picker.kind);
        let kind = engine.kind;
        let installed = self.versions(kind);
        let (mut close, mut refresh) = (false, false);
        card(ui, p, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| card_title(ui, &format!("Install {}", engine.label), &source_line(engine), p));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = ghost_button(ui, "Close", Icon::Close, p).clicked();
                    let state = self.index.get(&kind);
                    let loading = state.is_some_and(|s| s.rx.is_some());
                    let indexed = !matches!(engine.source().map(|s| &s.index), None | Some(engines::Index::None));
                    if loading {
                        muted(ui, p, "reading the version list…");
                    } else if indexed {
                        refresh = ghost_button(ui, "Refresh", Icon::Refresh, p).clicked();
                        match state.map_or(0, |s| s.at) {
                            0 => muted(ui, p, "version list not read yet"),
                            at => muted(ui, p, format!("list read {}", age(at))),
                        }
                    } else {
                        muted(ui, p, "no version index for this source");
                    }
                });
            });
            if let Some(error) = self.index.get(&kind).and_then(|s| s.error.as_ref()) {
                ui.label(RichText::new(format!("{error}. Showing the versions glint already knows.")).color(p.warning).size(10.5));
            }
            if let Some(job) = self.job.as_ref() {
                ui.horizontal(|ui| {
                    muted(ui, p, format!("installing {} {}: {}", job.kind.label(), job.version, job.progress));
                    if ghost_button(ui, "Cancel install", Icon::Close, p).clicked() {
                        actions.push(Action::CancelInstall);
                    }
                });
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut picker.filter).hint_text("filter: 8.3, lts, stable…").desired_width(200.0).margin(FIELD));
                if catalog::accepts_typed(kind) {
                    ui.add_space(12.0);
                    ui.add(egui::TextEdit::singleline(&mut picker.typed).hint_text("exact version").desired_width(120.0).margin(FIELD));
                    let typed = picker.typed.trim();
                    let known = installed.iter().any(|v| v == typed);
                    if action_button(ui, "Install exact", Icon::Download, false, p, !typed.is_empty() && !known).clicked() {
                        match catalog::typed(kind, typed) {
                            Some(rel) => actions.push(Action::Install(rel)),
                            None => self.last_error = Some(format!("\"{typed}\" is not a version (digits and dots, e.g. 8.4.1)")),
                        }
                    }
                }
            });
            ui.add_space(6.0);
            let needle = picker.filter.trim().to_lowercase();
            let list: Vec<&Release> = self
                .releases
                .iter()
                .filter(|r| r.kind == kind)
                .filter(|r| needle.is_empty() || r.version.starts_with(&needle) || r.tags.iter().any(|t| t.to_lowercase().contains(&needle)))
                .collect();
            if list.is_empty() {
                muted(ui, p, "No version matches.");
            }
            let mut groups: Vec<(String, Vec<&Release>)> = Vec::new();
            for rel in list {
                let series = engine.series(&rel.version);
                match groups.last_mut() {
                    Some((name, items)) if *name == series => items.push(rel),
                    _ => groups.push((series, vec![rel])),
                }
            }
            egui::ScrollArea::vertical().max_height(360.0).id_salt(("picker", engine.slug)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                for (i, (series, items)) in groups.iter().enumerate() {
                    let title = format!("{} {series}  ·  {} version{}", engine.label, items.len(), if items.len() == 1 { "" } else { "s" });
                    egui::CollapsingHeader::new(RichText::new(title).color(p.text).size(11.5))
                        .id_salt(("series", engine.slug, series.as_str()))
                        .default_open(i < 2 || !needle.is_empty())
                        .show(ui, |ui| {
                            for rel in items {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(&rel.version).color(p.text).font(bold(12.0)));
                                    for tag in &rel.tags {
                                        let fill = match tag.as_str() {
                                            "latest" => p.accent,
                                            "archive" | "prerelease" | "RC" | "mainline" => p.idle_fill,
                                            _ => p.success_fill,
                                        };
                                        badge(ui, tag, fill, p);
                                    }
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if installed.contains(&rel.version) {
                                            badge(ui, "Installed", p.success_fill, p);
                                        } else if action_button(ui, "Install", Icon::Download, false, p, self.job.is_none()).clicked() {
                                            actions.push(Action::Install((*rel).clone()));
                                        }
                                    });
                                });
                            }
                        });
                }
            });
        });
        ui.add_space(12.0);
        if refresh {
            self.ensure_index(kind, true);
        }
        if !close {
            self.picker = Some(picker);
        }
    }

    /// Engines that are not installed yet, grouped, each a compact row with an install picker.
    fn catalogue(&mut self, ui: &mut Ui, p: &Palette, actions: &mut Vec<Action>) {
        let available: Vec<&'static Engine> = ENGINES.iter().filter(|e| !self.is_installed(e.kind)).collect();
        let mut pick = false;
        card(ui, p, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| card_title(ui, "Catalogue", "Every engine glint can install; you choose the engine and its exact version", p));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    pick = ghost_button(ui, "Install from file…", Icon::Folder, p).on_hover_text("An archive you downloaded yourself. Dropping it on this window does the same.").clicked();
                    ui.add(egui::TextEdit::singleline(&mut self.catalog_filter).hint_text("search engines").desired_width(180.0).margin(FIELD));
                });
            });
            let needle = self.catalog_filter.trim().to_lowercase();
            let mut any = false;
            for group in Group::ALL {
                let rows: Vec<&Engine> = available
                    .iter()
                    .copied()
                    .filter(|e| e.group == group)
                    .filter(|e| needle.is_empty() || e.label.to_lowercase().contains(&needle) || e.hint.to_lowercase().contains(&needle) || e.slug.contains(&needle))
                    .collect();
                if rows.is_empty() {
                    continue;
                }
                any = true;
                // What this OS cannot install is one line of names, not a row and a dead button each.
                let (rows, missing): (Vec<&Engine>, Vec<&Engine>) = rows.into_iter().partition(|e| e.source().is_some());
                ui.add_space(6.0);
                egui::CollapsingHeader::new(RichText::new(format!("{}  ·  {}", group.label(), rows.len())).color(p.text).font(bold(12.0)))
                    .id_salt(("catalogue", group.label()))
                    .default_open(true)
                    .open((!needle.is_empty()).then_some(true))
                    .show(ui, |ui| {
                        for engine in rows {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(engine.label).color(p.text).font(bold(12.5)));
                                source_pills(ui, p, engine);
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    match self.job.as_ref().filter(|j| j.kind == engine.kind) {
                                        Some(job) => {
                                            if ghost_button(ui, "Cancel install", Icon::Close, p).clicked() {
                                                actions.push(Action::CancelInstall);
                                            }
                                            muted(ui, p, format!("{}: {}", job.version, job.progress));
                                        }
                                        None => {
                                            if action_button(ui, "Install…", Icon::Download, false, p, true).clicked() {
                                                actions.push(Action::OpenPicker(engine.kind));
                                            }
                                        }
                                    }
                                    hint_line(ui, p, engine);
                                });
                            });
                        }
                        if !missing.is_empty() {
                            let names: Vec<&str> = missing.iter().map(|e| e.label).collect();
                            ui.add(egui::Label::new(RichText::new(format!("Not available on this OS yet: {}", names.join(", "))).color(p.faint).size(10.5)).wrap());
                        }
                    });
            }
            if !any {
                ui.add_space(8.0);
                muted(ui, p, if needle.is_empty() { "Everything in the catalogue is installed." } else { "No engine matches the search." });
            }
        });
        if pick && self.pick_rx.is_none() {
            self.pick_file();
        }
    }
}

struct CardView<'a> {
    active: Option<String>,
    rows: Vec<Row>,
    busy: Option<&'a SqlJob>,
    setup_open: Option<&'a (Kind, String)>,
    job: Option<&'a Job>,
    confirm: Option<&'a (Kind, String)>,
    notes: Vec<String>,
    restart: &'a [String],
    open: Option<(&'static str, String)>,
    php_ready: bool,
}

/// Hint (and the "cannot run yet" note) in the space left of right-aligned buttons, cut with "…".
fn hint_line(ui: &mut Ui, p: &Palette, engine: &Engine) {
    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
        if engine.note.is_empty() {
            ui.add(egui::Label::new(RichText::new(engine.hint).color(p.muted).size(11.0)).truncate());
        } else {
            let text = format!("{} · {}", engine.hint, engine.note);
            ui.add(egui::Label::new(RichText::new(text).color(p.warning).size(11.0)).truncate()).on_hover_text(engine.note);
        }
    });
}

/// One installed engine inside the "Installed" card: a header line, then one line per version.
fn engine_block(ui: &mut Ui, p: &Palette, engine: &Engine, view: &CardView, sql_pw: &mut String, actions: &mut Vec<Action>) {
    let kind = engine.kind;
    let controls = matches!(engine.run, Run::Sql(_) | Run::Simple(_));
    let is_sql = matches!(engine.run, Run::Sql(_));
    ui.horizontal(|ui| {
        ui.label(RichText::new(engine.label).color(p.text).font(bold(13.5)));
        source_pills(ui, p, engine);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if let Some(job) = view.job.filter(|j| j.kind == kind) {
                if ghost_button(ui, "Cancel install", Icon::Close, p).clicked() {
                    actions.push(Action::CancelInstall);
                }
                muted(ui, p, format!("{}: {}", job.version, job.progress));
            } else if engine.source().is_some() {
                let label = if engine.versioned || engine.multi { "Add version…" } else { "Reinstall…" };
                if ghost_button(ui, label, Icon::Download, p).clicked() {
                    actions.push(Action::OpenPicker(kind));
                }
            }
            if let Some((label, url)) = &view.open {
                let up = view.rows.iter().any(|r| r.state == "running");
                if action_button(ui, label, Icon::External, false, p, up).clicked() {
                    actions.push(Action::OpenUrl(url.clone()));
                }
            }
            if engines::simple(kind).is_some_and(|s| !s.php_ini.is_empty())
                && view.php_ready
                && ghost_button(ui, "Use in php.ini", Icon::Settings, p).clicked()
            {
                actions.push(Action::PhpIni(kind));
            }
            if engine.multi && view.rows.len() > 1 {
                let versions: Vec<String> = view.rows.iter().map(|r| r.ver.clone()).collect();
                default_combo(ui, "card-default", kind, &versions, view.active.as_deref(), "Default: ", actions);
            }
            hint_line(ui, p, engine);
        });
    });
    if let Some(source) = engine.source().filter(|s| !s.note.is_empty() && s.trust != Trust::Community) {
        muted(ui, p, source.note);
    }
    if !engine.env.is_empty() {
        let names: Vec<&str> = engine.env.iter().map(|(name, _)| *name).collect();
        muted(ui, p, format!("its shims and the glint Terminal set {}", names.join(", ")));
    }
    for note in &view.notes {
        ui.label(RichText::new(note).color(p.warning).size(10.5));
    }
    for row in &view.rows {
        let ver = &row.ver;
        let busy = view.busy.is_some_and(|j| j.kind == kind && &j.ver == ver);
        let setup_open = view.setup_open.is_some_and(|(k, v)| *k == kind && v == ver);
        ui.horizontal(|ui| {
            ui.add_space(14.0);
            let name = ui
                .add(egui::Label::new(RichText::new(ver).color(p.text).font(bold(12.5))).sense(egui::Sense::click()))
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text("Config files and logs");
            if name.clicked() {
                actions.push(Action::OpenDetail(kind, ver.clone()));
            }
            match if busy { "setting up…" } else { row.state } {
                "" => {}
                "running" => {
                    badge(ui, "Running", p.success_fill, p);
                }
                "stopped" => {
                    badge(ui, "Stopped", p.idle_fill, p);
                }
                "needs setup" => {
                    badge(ui, "Needs setup", p.warning_fill, p);
                }
                other => {
                    badge(ui, other, p.warning_fill, p);
                }
            }
            if view.active.as_deref() == Some(ver.as_str()) && (engine.multi || view.rows.len() > 1) {
                badge(ui, "Default", p.accent, p).on_hover_text(DEFAULT_TIP);
            }
            if !row.ports.is_empty() {
                muted(ui, p, row.ports.as_str());
            }
            // Left to right: Files, service control, Set as default, Uninstall (destructive last).
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some((k, v)) = view.confirm.filter(|(k, v)| *k == kind && v == ver) {
                    if ghost_button(ui, "Cancel", Icon::Close, p).clicked() {
                        actions.push(Action::CancelConfirm);
                    }
                    if action_button(ui, "Remove", Icon::Trash, true, p, true).clicked() {
                        actions.push(Action::Uninstall(*k, v.clone()));
                    }
                } else if ghost_button(ui, "Uninstall", Icon::Trash, p).clicked() {
                    actions.push(Action::AskUninstall(kind, ver.clone()));
                }
                if view.active.as_deref() != Some(ver.as_str())
                    && engine.multi
                    && ghost_button(ui, "Set as default", Icon::Check, p).on_hover_text(format!("{DEFAULT_TIP}\n{}.", super::default_note(kind))).clicked()
                {
                    actions.push(Action::SetActive(kind, ver.clone()));
                }
                if controls && !busy {
                    match row.state {
                        "running" => {
                            if ghost_button(ui, "Stop", Icon::Close, p).clicked() {
                                actions.push(Action::Stop(kind, ver.clone()));
                            }
                        }
                        "stopped" => {
                            if action_button(ui, "Start", Icon::Play, false, p, true).clicked() {
                                actions.push(Action::Start(kind, ver.clone()));
                            }
                        }
                        "needs setup" if is_sql && setup_open => {
                            if ghost_button(ui, "Cancel", Icon::Close, p).clicked() {
                                actions.push(Action::SetupOpen(None));
                            }
                            if action_button(ui, "Initialize", Icon::Play, false, p, true).clicked() {
                                actions.push(Action::Setup(kind, ver.clone()));
                            }
                            ui.add(
                                egui::TextEdit::singleline(sql_pw)
                                    .password(true)
                                    .hint_text("root password")
                                    .desired_width(190.0)
                                    .margin(FIELD),
                            );
                        }
                        "needs setup" if is_sql => {
                            if ghost_button(ui, "Set up with password", Icon::Lock, p)
                                .on_hover_text("Choose a root password instead of the default empty one")
                                .clicked()
                            {
                                actions.push(Action::SetupOpen(Some((kind, ver.clone()))));
                            }
                            // Default like Laragon: root without a password, reachable only on 127.0.0.1.
                            if action_button(ui, "Set up", Icon::Settings, false, p, true)
                                .on_hover_text("Initialize with user root and no password (listens on 127.0.0.1 only)")
                                .clicked()
                            {
                                sql_pw.clear();
                                actions.push(Action::Setup(kind, ver.clone()));
                            }
                        }
                        _ => {}
                    }
                }
                if ghost_button(ui, "Files", Icon::FileText, p).clicked() {
                    actions.push(Action::OpenDetail(kind, ver.clone()));
                }
            });
        });
        if matches!(engine.run, Run::PhpPool) && view.restart.contains(ver) {
            ui.horizontal(|ui| {
                ui.add_space(14.0);
                ui.label(RichText::new("restart PHP to apply").color(p.warning).size(10.0));
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use eframe::egui;

    use super::super::super::config::Settings;
    use super::super::paths::Kind;
    use super::super::sites::Web;
    use super::super::{pick_db, pick_web, EnvState};
    use super::Action;

    fn only(kinds: &'static [Kind]) -> impl Fn(Kind) -> bool {
        move |k| kinds.contains(&k)
    }

    #[test]
    fn new_site_and_project_servers_fall_back_to_auto() {
        assert_eq!(pick_web("", only(&[])), Web::Apache);
        assert_eq!(pick_web("", only(&[Kind::Nginx, Kind::Frankenphp])), Web::Nginx);
        assert_eq!(pick_web("", only(&[Kind::Apache, Kind::Nginx])), Web::Apache);
        assert_eq!(pick_web("nginx", only(&[Kind::Apache, Kind::Nginx])), Web::Nginx);
        assert_eq!(pick_web("frankenphp", only(&[Kind::Apache, Kind::Frankenphp])), Web::Frankenphp);
        assert_eq!(pick_web("frankenphp", only(&[Kind::Nginx])), Web::Nginx, "not installed: Auto");
        let running = vec![(Kind::Mysql, String::from("8.4.3")), (Kind::Mariadb, String::from("11.8.2"))];
        assert_eq!(pick_db("", &running), Some(running[0].clone()));
        assert_eq!(pick_db("mariadb", &running), Some(running[1].clone()));
        assert_eq!(pick_db("mariadb", &running[..1]), Some(running[0].clone()), "not running: Auto");
        assert_eq!(pick_db("postgres", &running), Some(running[0].clone()), "not running: Auto");
        let with_pg = vec![running[0].clone(), (Kind::Postgres, String::from("18.7"))];
        assert_eq!(pick_db("postgres", &with_pg), Some(with_pg[1].clone()));
        assert_eq!(pick_db("mysql", &[]), None);
    }

    /// The Environment page over two fake PHP installs in a scratch root: the Defaults card and
    /// its combos render, a pick through the page's handler switches `active_php` and rewrites
    /// the php shim, the new-site server falls back to Auto while not installed, no ID clashes.
    #[test]
    #[ignore]
    fn real_defaults_card() {
        use super::super::super::theme;
        let (mut env, mut settings) = super::super::scratch::env("defaults", &[], &[]);
        let apps = env.paths.root.join("apps");
        let _ = fs::remove_dir_all(&apps);
        for ver in ["8.3.30", "8.4.15"] {
            let dir = apps.join(format!("php-{ver}"));
            fs::create_dir_all(&dir).unwrap();
            for exe in ["php", "php.exe", "php-cgi", "php-cgi.exe"] {
                fs::write(dir.join(exe), "").unwrap();
            }
        }
        env.refresh();
        assert_eq!(env.active(Kind::Php).as_deref(), Some("8.4.15"));
        let shim = env.shim_dir().join(if cfg!(windows) { "php.cmd" } else { "php" });
        let read = || fs::read_to_string(&shim).unwrap();
        assert!(read().contains("php-8.4.15"), "{}", read());

        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        theme::apply(&ctx, &settings);
        let p = theme::Palette::from_settings(&settings);
        let input = || egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 4000.0))), ..Default::default() };
        let frame = |env: &mut EnvState, settings: &mut Settings| {
            let mut text = String::new();
            for _ in 0..2 {
                let mut out = ctx.run_ui(input(), |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| env.show_environment(ui, &p, settings));
                });
                out.textures_delta.clear();
                text = out.shapes.iter().filter_map(|s| if let egui::Shape::Text(t) = &s.shape { Some(t.galley.text().to_string()) } else { None }).collect::<Vec<_>>().join("\n");
            }
            assert!(!text.contains("ID clash") && !text.contains("Double use"), "{text}");
            text
        };
        let text = frame(&mut env, &mut settings);
        for needle in ["Defaults", "PATH", "Default: 8.4.15", "New sites", "Auto (Apache)", "New projects' database", "Set as default"] {
            assert!(text.contains(needle), "lacks {needle}: {text}");
        }
        assert!(!text.contains("Set active") && !text.lines().any(|l| l == "Active"), "{text}");

        env.act(Action::SetActive(Kind::Php, String::from("8.3.30")), &mut settings);
        assert!(env.last_error.is_none(), "{:?}", env.last_error);
        assert_eq!(env.active(Kind::Php).as_deref(), Some("8.3.30"));
        assert_eq!(settings.env_active.get("php").map(String::as_str), Some("8.3.30"));
        assert_eq!(Settings::load().0.env_active.get("php").map(String::as_str), Some("8.3.30"), "saved to the scratch config");
        assert!(read().contains("php-8.3.30") && !read().contains("php-8.4.15"), "{}", read());
        let text = frame(&mut env, &mut settings);
        assert!(text.contains("Default: 8.3.30") && text.contains("PHP 8.3.30 is the default now"), "{text}");

        env.act(Action::Pref(true, "nginx"), &mut settings);
        env.act(Action::Pref(false, "postgres"), &mut settings);
        assert_eq!(env.default_web(), Web::Apache, "Nginx not installed: Auto");
        let text = frame(&mut env, &mut settings);
        assert!(text.contains("Nginx is not installed") && text.contains("PostgreSQL is not installed"), "{text}");
        fs::create_dir_all(apps.join("nginx-1.30.0")).unwrap();
        env.refresh();
        assert_eq!(env.default_web(), Web::Nginx);
        let saved = Settings::load().0;
        assert_eq!((saved.env_default_web.as_str(), saved.env_default_db.as_str()), ("nginx", "postgres"));
        println!("php shim now: {}", read().trim());
    }
}
