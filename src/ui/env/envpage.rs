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
                    if action_button(ui, "Start stack", Icon::Play, false, &p, true).clicked() {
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
                for engine in ENGINES {
                    let Some(slug) = engine.toggle() else { continue };
                    if !self.is_installed(engine.kind) {
                        continue;
                    }
                    let before = self.uses(slug);
                    let mut on = before;
                    if ui.checkbox(&mut on, engine.label).changed() {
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
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ghost_button(ui, "Install from file…", Icon::Folder, &p).clicked() && self.pick_rx.is_none() {
                        self.pick_file();
                    }
                    muted(ui, &p, "or drop an archive on this window");
                });
            });
        });
        ui.add_space(12.0);
        self.show_wizard(ui, &p);
        let dropped = ui.ctx().input(|i| i.raw.dropped_files.clone());
        if let Some(path) = dropped.iter().map(|f| f.path().to_path_buf()).find(|p| !p.as_os_str().is_empty()) {
            self.install_local(path);
        }
        if any_installed {
            ui.horizontal(|ui| {
                ui.add_space(4.0);
                muted(ui, &p, "Jump to");
                for name in ["Installed", "Ports", "Command line", "Catalogue"] {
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
        if let Some(notice) = self.notice.clone() {
            p.banner(p.success_fill).show_glass(ui, &p, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(notice).color(p.text).size(11.0));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ghost_button(ui, "Dismiss", Icon::Close, &p).clicked() {
                            self.notice = None;
                        }
                    });
                });
            });
            ui.add_space(10.0);
        }

        let mut actions = Vec::new();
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
            ui.add_space(12.0);
            self.anchor(ui, "Ports");
            self.ports_card(ui, &p, settings);
            self.anchor(ui, "Command line");
            self.path_card(ui, &p);
            ui.add_space(12.0);
        }
        self.anchor(ui, "Catalogue");
        self.catalogue(ui, &p, &mut actions);

        for action in actions {
            match action {
                Action::SetActive(kind, ver) => {
                    if let Err(e) = self.set_active(kind, ver, settings) {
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
                        continue;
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

    pub(super) fn ports_card(&mut self, ui: &mut Ui, p: &Palette, settings: &mut Settings) {
        let current = self.current_ports();
        let shown: Vec<bool> = engines::ports().map(|(engine, _)| self.is_installed(engine.kind)).collect();
        if !shown.contains(&true) {
            return;
        }
        card(ui, p, |ui| {
            ui.set_width(ui.available_width());
            card_title(ui, "Ports", "Listening on 127.0.0.1 only; every port must differ from all others", p);
            ui.add_space(8.0);
            let pairs = (ui.available_width() / 200.0).floor().max(1.0) as usize;
            egui::Grid::new("env-ports").num_columns(pairs * 2).spacing([10.0, 8.0]).show(ui, |ui| {
                let mut in_row = 0;
                for (i, (_, port)) in engines::ports().enumerate() {
                    if !shown[i] {
                        continue;
                    }
                    ui.label(RichText::new(port.label).color(p.muted).size(11.0));
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut self.port_draft[i]).range(1..=65535));
                        ui.add_space(14.0);
                    });
                    in_row += 1;
                    if in_row % pairs == 0 {
                        ui.end_row();
                    }
                }
            });
            if self.port_draft != current {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if action_button(ui, "Save ports", Icon::Check, false, p, true).clicked() {
                        match self.save_ports(settings) {
                            Ok(()) => self.last_error = None,
                            Err(e) => self.last_error = Some(e),
                        }
                    }
                    if ghost_button(ui, "Revert", Icon::Close, p).clicked() {
                        self.port_draft = current;
                    }
                });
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
        card(ui, p, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| card_title(ui, "Catalogue", "Every engine glint can install; you choose the engine and its exact version", p));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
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
                                            if action_button(ui, "Install…", Icon::Download, false, p, engine.source().is_some()).clicked() {
                                                actions.push(Action::OpenPicker(engine.kind));
                                            }
                                        }
                                    }
                                    hint_line(ui, p, engine);
                                });
                            });
                        }
                    });
            }
            if !any {
                ui.add_space(8.0);
                muted(ui, p, if needle.is_empty() { "Everything in the catalogue is installed." } else { "No engine matches the search." });
            }
        });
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
                badge(ui, "Active", p.accent, p);
            }
            if !row.ports.is_empty() {
                muted(ui, p, row.ports.as_str());
            }
            // Left to right: Files, service control, Set active, Uninstall (destructive last).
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
                    && ghost_button(ui, "Set active", Icon::Check, p).clicked()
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
