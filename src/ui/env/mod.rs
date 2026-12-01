mod apache;
mod catalog;
mod fetch;
pub(crate) mod hosts;
mod paths;
mod phpini;
mod platform;
mod procs;
mod sites;

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use eframe::egui::{self, RichText, Ui};

pub use paths::{EnvPaths, Kind};

use super::config::Settings;
use super::icons::Icon;
use super::theme::Palette;
use super::{action_button, card, card_title, ghost_button, open_path};
use catalog::{merged, Release};
use fetch::JobMsg;

struct Job {
    kind: Kind,
    version: String,
    rx: Receiver<JobMsg>,
    progress: String,
}

enum Action {
    Install(Release),
    AskUninstall(Kind, String),
    Uninstall(Kind, String),
    CancelConfirm,
    OpenIni(String),
    ToggleExtensions(String),
    ToggleExt { version: String, name: String, on: bool },
}

#[derive(Clone)]
struct Form {
    index: Option<usize>,
    host: String,
    root: String,
    php: String,
    ssl: bool,
    error: Option<String>,
}

enum SiteAction {
    Add,
    Edit(usize),
    Delete(usize),
    Open(usize),
}

enum FormAction {
    Save,
    Cancel,
    Browse,
}

pub struct EnvState {
    pub paths: EnvPaths,
    releases: Vec<Release>,
    releases_rx: Option<Receiver<Vec<Release>>>,
    offline: bool,
    installed: BTreeMap<Kind, Vec<String>>,
    job: Option<Job>,
    confirm: Option<(Kind, String)>,
    ext_open: Option<String>,
    restart: Vec<String>,
    last_error: Option<String>,
    php_port_base: u16,
    mysql_port: u16,
    http: u16,
    https: u16,
    sup: procs::Supervisor,
    sites: Vec<sites::Site>,
    sites_error: Option<String>,
    form: Option<Form>,
    conflicts: Vec<String>,
    applied_hosts: Vec<String>,
    autostart: bool,
}

impl EnvState {
    pub fn load(settings: &Settings) -> Self {
        let paths = EnvPaths::new(&settings.env_root);
        let mut installed = BTreeMap::new();
        for kind in Kind::ALL {
            installed.insert(kind, fetch::installed(&paths, kind));
        }
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(fetch_releases());
        });
        let sites_path = super::config::config_dir().join("sites.tsv");
        let (sites, sites_error) = sites::load(&sites_path);
        let system_hosts = hosts::system_content().unwrap_or_default();
        let listed: Vec<String> = sites.iter().map(|s| s.host.clone()).collect();
        let conflicts = hosts::foreign_conflicts(&system_hosts, &listed);
        let applied_hosts = hosts::managed_hosts(&system_hosts);
        let mut sup = procs::Supervisor::new(paths.logs());
        sup.adopt(&paths.logs());
        let autostart = settings.env_autostart;
        let mut state = Self {
            paths,
            releases: merged(catalog::builtin(), Vec::new()),
            releases_rx: Some(rx),
            offline: false,
            installed,
            job: None,
            confirm: None,
            ext_open: None,
            restart: Vec::new(),
            last_error: None,
            php_port_base: settings.php_port_base,
            mysql_port: settings.mysql_port,
            http: settings.apache_http,
            https: settings.apache_https,
            sup,
            sites,
            sites_error,
            form: None,
            conflicts,
            applied_hosts,
            autostart,
        };
        if autostart && !state.sites.is_empty() {
            if let Err(e) = state.start_stack() {
                state.last_error = Some(e);
            }
        }
        state
    }

    pub fn tick(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.releases_rx {
            match rx.try_recv() {
                Ok(live) => {
                    self.releases = merged(catalog::builtin(), live);
                    self.releases_rx = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.offline = true;
                    self.releases_rx = None;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        let mut done = None;
        if let Some(job) = &mut self.job {
            loop {
                match job.rx.try_recv() {
                    Ok(JobMsg::Progress(step)) => job.progress = step,
                    Ok(JobMsg::Done(result)) => {
                        done = Some(result);
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        done = Some(Err(String::from("install thread stopped")));
                        break;
                    }
                }
            }
        }
        if let Some(result) = done {
            self.job = None;
            match result {
                Ok(_) => {
                    self.refresh();
                    self.last_error = None;
                }
                Err(e) => self.last_error = Some(e),
            }
        }
        if self.job.is_some() || self.releases_rx.is_some() {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        self.sup.tick();
        if self.stack_running() {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
    }

    fn refresh(&mut self) {
        for kind in Kind::ALL {
            self.installed.insert(kind, fetch::installed(&self.paths, kind));
        }
    }

    pub fn show_environment(&mut self, ui: &mut Ui, p: &Palette, settings: &mut Settings) {
        let p = *p;
        card(ui, &p, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                card_title(ui, "Stack", "Apache and PHP pools for saved sites", &p);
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
                    if ui.checkbox(&mut self.autostart, "Start on launch").changed() {
                        settings.env_autostart = self.autostart;
                        if let Err(e) = settings.save() {
                            self.autostart = !self.autostart;
                            settings.env_autostart = self.autostart;
                            self.last_error = Some(e);
                        }
                    }
                });
            });
        });
        ui.add_space(12.0);
        if let Some(error) = self.last_error.clone() {
            egui::Frame::new()
                .fill(super::theme::alpha(p.danger, 24))
                .corner_radius(8)
                .inner_margin(10)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(error).color(p.danger).size(11.0));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if action_button(ui, "Dismiss", Icon::Close, false, &p, true).clicked() {
                                self.last_error = None;
                            }
                        });
                    });
                });
            ui.add_space(10.0);
        }
        if self.offline {
            ui.label(
                RichText::new("offline: showing built-in versions")
                    .color(p.faint)
                    .size(10.5),
            );
            ui.add_space(6.0);
        }

        let mut actions = Vec::new();
        for kind in Kind::ALL {
            let installed = self.installed.get(&kind).map(Vec::as_slice).unwrap_or(&[]);
            actions.extend(kind_card(
                ui,
                &p,
                kind,
                installed,
                &self.releases,
                self.job.as_ref(),
                self.confirm.as_ref(),
                self.ext_open.as_deref(),
                &self.restart,
                &self.paths,
                self.php_port_base,
                self.mysql_port,
            ));
            ui.add_space(12.0);
        }

        for action in actions {
            match action {
                Action::Install(rel) => match spawn(&rel, &self.paths) {
                    Ok(rx) => {
                        self.job = Some(Job {
                            kind: rel.kind,
                            version: rel.version,
                            rx,
                            progress: String::from("starting"),
                        });
                        self.confirm = None;
                    }
                    Err(e) => self.last_error = Some(e),
                },
                Action::AskUninstall(kind, ver) => self.confirm = Some((kind, ver)),
                Action::CancelConfirm => self.confirm = None,
                Action::Uninstall(kind, ver) => {
                    self.confirm = None;
                    match fetch::uninstall(&self.paths, kind, &ver) {
                        Ok(()) => {
                            self.restart.retain(|v| v != &ver);
                            if self.ext_open.as_deref() == Some(ver.as_str()) {
                                self.ext_open = None;
                            }
                            self.refresh();
                        }
                        Err(e) => self.last_error = Some(e),
                    }
                }
                Action::OpenIni(ver) => {
                    let ini = self.paths.app_dir(Kind::Php, &ver).join("php.ini");
                    if let Err(e) = open_path(&ini) {
                        self.last_error = Some(e);
                    }
                }
                Action::ToggleExtensions(ver) => {
                    self.ext_open = if self.ext_open.as_deref() == Some(ver.as_str()) {
                        None
                    } else {
                        Some(ver)
                    };
                }
                Action::ToggleExt { version, name, on } => {
                    let ini = self.paths.app_dir(Kind::Php, &version).join("php.ini");
                    match fs::read_to_string(&ini) {
                        Ok(text) => {
                            let updated = phpini::set_extension(&text, &name, on);
                            if let Err(e) = fs::write(&ini, updated) {
                                self.last_error = Some(format!("Could not write php.ini: {e}"));
                            } else if !self.restart.contains(&version) {
                                self.restart.push(version);
                            }
                        }
                        Err(e) => self.last_error = Some(format!("Could not read php.ini: {e}")),
                    }
                }
            }
        }
    }

    pub fn show_sites(&mut self, ui: &mut Ui, p: &Palette) {
        let p = *p;
        if let Some(error) = self.sites_error.clone() {
            egui::Frame::new()
                .fill(super::theme::alpha(p.danger, 24))
                .corner_radius(8)
                .inner_margin(10)
                .show(ui, |ui| {
                    ui.label(RichText::new(error).color(p.danger).size(11.0));
                });
            ui.add_space(8.0);
        }
        if !self.conflicts.is_empty() {
            egui::Frame::new()
                .fill(super::theme::alpha(p.warning, 24))
                .corner_radius(8)
                .inner_margin(10)
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(format!(
                            "hosts file also maps {} outside glint's block",
                            self.conflicts.join(", ")
                        ))
                        .color(p.warning)
                        .size(11.0),
                    );
                });
            ui.add_space(8.0);
        }

        let mut action = None;
        card(ui, &p, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                card_title(ui, "Sites", "Local *.test sites and their PHP versions", &p);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if action_button(ui, "Add site", Icon::Plus, false, &p, true).clicked() {
                        action = Some(SiteAction::Add);
                    }
                    if self.applied_hosts != self.host_list()
                        && ghost_button(ui, "Update hosts", Icon::Refresh, &p).clicked()
                    {
                        match self.sync_hosts() {
                            Ok(()) => self.last_error = None,
                            Err(e) => self.last_error = Some(e),
                        }
                    }
                });
            });
            ui.add_space(8.0);
            if self.sites.is_empty() {
                ui.label(
                    RichText::new("No sites yet. Add one to generate a vhost and hosts entry.")
                        .color(p.muted)
                        .size(11.0),
                );
            }
            for (idx, site) in self.sites.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        let url = format!("{}:{}", site.host, self.http);
                        ui.label(RichText::new(url).color(p.text).size(12.0).strong());
                        ui.label(
                            RichText::new(format!(
                                "{} — PHP {}{}",
                                site.root.display(),
                                site.php,
                                if site.ssl { " — HTTPS" } else { "" }
                            ))
                            .color(p.faint)
                            .size(10.0),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ghost_button(ui, "Delete", Icon::Trash, &p).clicked() {
                            action = Some(SiteAction::Delete(idx));
                        }
                        if ghost_button(ui, "Edit", Icon::Settings, &p).clicked() {
                            action = Some(SiteAction::Edit(idx));
                        }
                        if ghost_button(ui, "Open", Icon::External, &p).clicked() {
                            action = Some(SiteAction::Open(idx));
                        }
                    });
                });
                ui.separator();
            }
        });

        let mkcert_ready = self.mkcert_ready();
        let php_versions = self.php_options();
        let mut form_action = None;
        if let Some(form) = self.form.as_mut() {
            ui.add_space(12.0);
            card(ui, &p, |ui| {
                ui.set_width(ui.available_width());
                card_title(
                    ui,
                    if form.index.is_some() { "Edit site" } else { "Add site" },
                    "Host name, document root and PHP version",
                    &p,
                );
                ui.add_space(10.0);
                egui::Grid::new("site-form")
                    .num_columns(2)
                    .spacing([18.0, 10.0])
                    .show(ui, |ui| {
                        ui.label(RichText::new("Host").color(p.muted).size(11.0));
                        ui.add(
                            egui::TextEdit::singleline(&mut form.host)
                                .hint_text("app.test")
                                .desired_width(320.0),
                        );
                        ui.end_row();

                        ui.label(RichText::new("Folder").color(p.muted).size(11.0));
                        ui.horizontal(|ui| {
                            let root_edit = ui.add(
                                egui::TextEdit::singleline(&mut form.root)
                                    .hint_text("D:/projects/app/public")
                                    .desired_width(320.0),
                            );
                            if root_edit.changed() && form.host.trim().is_empty() {
                                form.host = default_host(&form.root);
                            }
                            if ghost_button(ui, "Browse", Icon::Folder, &p).clicked() {
                                form_action = Some(FormAction::Browse);
                            }
                        });
                        ui.end_row();

                        ui.label(RichText::new("PHP").color(p.muted).size(11.0));
                        let selected = if form.php.is_empty() {
                            String::from("Select version")
                        } else {
                            form.php.clone()
                        };
                        egui::ComboBox::from_id_salt("site-php")
                            .selected_text(selected)
                            .show_ui(ui, |ui| {
                                for version in &php_versions {
                                    ui.selectable_value(&mut form.php, version.clone(), version);
                                }
                            });
                        ui.end_row();

                        ui.label(RichText::new("HTTPS").color(p.muted).size(11.0));
                        ui.add_enabled(
                            mkcert_ready,
                            egui::Checkbox::new(&mut form.ssl, "Use mkcert certificate"),
                        );
                        ui.end_row();
                    });
                if let Some(error) = &form.error {
                    ui.add_space(6.0);
                    ui.label(RichText::new(error).color(p.danger).size(11.0));
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if action_button(ui, "Save site", Icon::Check, false, &p, true).clicked() {
                        form_action = Some(FormAction::Save);
                    }
                    if ghost_button(ui, "Cancel", Icon::Close, &p).clicked() {
                        form_action = Some(FormAction::Cancel);
                    }
                });
            });
        }

        match action {
            Some(SiteAction::Add) => {
                self.form = Some(Form {
                    index: None,
                    host: String::new(),
                    root: String::new(),
                    php: php_versions.first().cloned().unwrap_or_default(),
                    ssl: false,
                    error: None,
                });
            }
            Some(SiteAction::Edit(idx)) => {
                if let Some(site) = self.sites.get(idx) {
                    self.form = Some(Form {
                        index: Some(idx),
                        host: site.host.clone(),
                        root: site.root.display().to_string(),
                        php: site.php.clone(),
                        ssl: site.ssl,
                        error: None,
                    });
                }
            }
            Some(SiteAction::Delete(idx)) => {
                if let Some(error) = &self.sites_error {
                    self.last_error = Some(format!("{error} (fix or delete the file first)"));
                } else if idx < self.sites.len() {
                    self.sites.remove(idx);
                    // Deleted from disk first; keep it gone and retry hosts via the button.
                    match self.commit_sites() {
                        Ok(()) => self.last_error = None,
                        Err(e) => self.last_error = Some(e),
                    }
                }
            }
            Some(SiteAction::Open(idx)) => {
                if let Some(site) = self.sites.get(idx) {
                    let _ = open_path(&PathBuf::from(format!(
                        "http://{}:{}/",
                        site.host, self.http
                    )));
                }
            }
            None => {}
        }

        match form_action {
            Some(FormAction::Save) => self.save_form(),
            Some(FormAction::Cancel) => self.form = None,
            Some(FormAction::Browse) => {
                if let Some(form) = self.form.as_ref() {
                    let target = sites::suggest_root(&PathBuf::from(form.root.trim()));
                    let _ = open_path(if target.is_dir() {
                        &target
                    } else {
                        &self.paths.root
                    });
                }
            }
            None => {}
        }
    }

    fn sites_path(&self) -> PathBuf {
        super::config::config_dir().join("sites.tsv")
    }

    fn php_options(&self) -> Vec<String> {
        let mut versions = self.installed.get(&Kind::Php).cloned().unwrap_or_default();
        if let Some(form) = self.form.as_ref() {
            if !form.php.is_empty() && !versions.iter().any(|v| v == &form.php) {
                versions.push(form.php.clone());
            }
        }
        versions
    }

    fn cert_for(&self, _host: &str) -> Option<(PathBuf, PathBuf)> {
        None
    }

    fn ssl_active(&self) -> bool {
        self.sites
            .iter()
            .any(|site| site.ssl && self.cert_for(&site.host).is_some())
    }

    fn mkcert_ready(&self) -> bool {
        self.installed
            .get(&Kind::Mkcert)
            .is_some_and(|versions| !versions.is_empty())
    }

    fn host_list(&self) -> Vec<String> {
        self.sites.iter().map(|site| site.host.clone()).collect()
    }

    fn php_ports(&self, version: &str) -> Vec<u16> {
        let first = php_first_port(version, self.php_port_base);
        (0..4).map(|i| first + i as u16).collect()
    }

    fn apache_root(&self) -> Result<PathBuf, String> {
        let version = self
            .installed
            .get(&Kind::Apache)
            .and_then(|versions| versions.last())
            .ok_or_else(|| String::from("Install Apache first"))?;
        Ok(self.paths.app_dir(Kind::Apache, version))
    }

    fn write_apache(&self) -> Result<(), String> {
        let root = self.apache_root()?;
        apache::write_all(
            &root,
            &self.paths,
            &self.sites,
            |version| self.php_ports(version),
            self.http,
            self.https,
            |host| self.cert_for(host),
        )
    }

    fn commit_sites(&mut self) -> Result<(), String> {
        if let Some(error) = &self.sites_error {
            return Err(format!("{error} (fix or delete the file first)"));
        }
        sites::save(&self.sites_path(), &self.sites)?;
        self.write_apache()?;
        if self.host_list() != self.applied_hosts {
            self.sync_hosts()?;
        }
        if self.sup.is_running("apache") {
            self.sup.stop("apache", None, Duration::from_secs(3));
            self.start_apache()?;
        }
        Ok(())
    }

    /// Rewrite the glint block in the hosts file from the current site list.
    fn sync_hosts(&mut self) -> Result<(), String> {
        let current = self.host_list();
        let content = hosts::system_content()?;
        if !current.is_empty() || content.contains("# glint-begin") {
            hosts::apply_elevated(&hosts::merge(&content, &current))?;
        }
        self.applied_hosts = current.clone();
        self.conflicts = hosts::foreign_conflicts(&content, &current);
        Ok(())
    }

    fn save_form(&mut self) {
        let Some(form) = self.form.clone() else {
            return;
        };
        let host = match sites::validate_host(&form.host) {
            Ok(host) => host,
            Err(e) => {
                self.form_error(e);
                return;
            }
        };
        if form.root.trim().is_empty() {
            self.form_error(String::from("Choose the site folder"));
            return;
        }
        let typed = PathBuf::from(form.root.trim());
        if !typed.is_dir() {
            self.form_error(format!("{} is not a folder", typed.display()));
            return;
        }
        let root = sites::suggest_root(&typed);
        if form.php.is_empty() {
            self.form_error(String::from("Select a PHP version"));
            return;
        }
        if let Some(error) = &self.sites_error {
            self.form_error(format!("{error} (fix or delete the file first)"));
            return;
        }
        if self
            .sites
            .iter()
            .enumerate()
            .any(|(idx, site)| site.host == host && form.index != Some(idx))
        {
            self.form_error(format!("{host} already has a site"));
            return;
        }
        let site = sites::Site {
            host,
            root,
            php: form.php.clone(),
            ssl: form.ssl && self.mkcert_ready(),
        };
        let index = match form.index {
            Some(idx) if idx < self.sites.len() => {
                self.sites[idx] = site;
                idx
            }
            _ => {
                self.sites.push(site);
                self.sites.len() - 1
            }
        };
        match self.commit_sites() {
            Ok(()) => {
                self.form = None;
                self.last_error = None;
            }
            Err(e) => {
                // sites.tsv already holds this site; retrying must update, not duplicate.
                if let Some(form) = self.form.as_mut() {
                    form.index = Some(index);
                }
                self.form_error(e);
            }
        }
    }

    fn form_error(&mut self, message: String) {
        if let Some(form) = self.form.as_mut() {
            form.error = Some(message);
        } else {
            self.last_error = Some(message);
        }
    }

    fn start_apache(&mut self) -> Result<(), String> {
        let root = self.apache_root()?;
        let httpd = root.join("bin").join("httpd.exe");
        if !httpd.is_file() {
            return Err(format!("{} is missing", httpd.display()));
        }
        let conf = self.paths.conf_apache().join("httpd.conf");
        let mut check = Command::new(&httpd);
        check.arg("-t").arg("-f").arg(&conf);
        let output = platform::run_hidden(&mut check)
            .output()
            .map_err(|e| format!("Could not run httpd -t: {e}"))?;
        if !output.status.success() {
            let mut message = String::from_utf8_lossy(&output.stdout).trim().to_string();
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            if !stderr.is_empty() {
                if !message.is_empty() {
                    message.push('\n');
                }
                message.push_str(&stderr);
            }
            return Err(if message.is_empty() {
                String::from("httpd -t failed")
            } else {
                message
            });
        }
        let mut ports = vec![self.http];
        if self.ssl_active() {
            ports.push(self.https);
        }
        let mut cmd = Command::new(&httpd);
        cmd.arg("-f").arg(&conf).current_dir(&root);
        self.sup.start(procs::Svc::Apache, cmd, &ports)
    }

    fn start_stack(&mut self) -> Result<(), String> {
        self.write_apache()?;
        let root = self.apache_root()?;
        let httpd = root.join("bin").join("httpd.exe");
        if !httpd.is_file() {
            return Err(format!("{} is missing", httpd.display()));
        }
        let mut work: Vec<(procs::Svc, PathBuf, u16)> = Vec::new();
        let mut versions: Vec<String> = Vec::new();
        for site in &self.sites {
            if !versions.contains(&site.php) {
                versions.push(site.php.clone());
            }
        }
        for version in versions {
            let installed = self
                .installed
                .get(&Kind::Php)
                .is_some_and(|list| list.iter().any(|v| v == &version));
            if !installed {
                return Err(format!("PHP {version} is not installed"));
            }
            let app = self.paths.app_dir(Kind::Php, &version);
            if !app.join("php-cgi.exe").is_file() {
                return Err(format!("{} is missing", app.join("php-cgi.exe").display()));
            }
            for (index, port) in self.php_ports(&version).into_iter().enumerate() {
                work.push((
                    procs::Svc::PhpCgi {
                        ver: version.clone(),
                        i: index as u8,
                    },
                    app.clone(),
                    port,
                ));
            }
        }
        let apache_running = self.sup.is_running("apache");
        for (svc, _, port) in &work {
            if !self.sup.is_running(&svc.key()) {
                ensure_free(*port)?;
            }
        }
        if !apache_running {
            ensure_free(self.http)?;
        }
        let mut started: Vec<String> = Vec::new();
        let mut items: Vec<(procs::Svc, Command, Vec<u16>)> = Vec::new();
        for (svc, app, port) in work {
            if self.sup.is_running(&svc.key()) {
                continue;
            }
            let key = svc.key();
            let mut cmd = Command::new(app.join("php-cgi.exe"));
            cmd.current_dir(&app)
                .arg("-b")
                .arg(format!("127.0.0.1:{port}"));
            started.push(key);
            items.push((svc, cmd, vec![port]));
        }
        if let Err(e) = self.sup.start_group(items) {
            return Err(e);
        }
        if !apache_running {
            if let Err(e) = self.start_apache() {
                for key in started {
                    self.sup.stop(&key, None, Duration::from_secs(2));
                }
                return Err(e);
            }
        }
        Ok(())
    }

    fn stop_stack(&mut self) {
        self.sup.stop("apache", None, Duration::from_secs(3));
        for version in self.pool_versions() {
            for i in 0..4u8 {
                let key = procs::Svc::PhpCgi { ver: version.clone(), i }.key();
                self.sup.stop(&key, None, Duration::from_secs(2));
            }
        }
        self.last_error = None;
    }

    fn pool_versions(&self) -> Vec<String> {
        let mut versions = self.installed.get(&Kind::Php).cloned().unwrap_or_default();
        for site in &self.sites {
            if !versions.contains(&site.php) {
                versions.push(site.php.clone());
            }
        }
        versions
    }

    fn stack_running(&self) -> bool {
        self.sup.is_running("apache")
            || self.pool_versions().iter().any(|version| {
                (0..4u8).any(|i| {
                    self.sup.is_running(
                        &procs::Svc::PhpCgi {
                            ver: version.clone(),
                            i,
                        }
                        .key(),
                    )
                })
            })
    }
}

fn spawn(rel: &Release, paths: &EnvPaths) -> Result<Receiver<JobMsg>, String> {
    Ok(fetch::spawn_install(rel.clone(), paths.clone()))
}

fn fetch_releases() -> Vec<Release> {
    use std::process::{Command, Stdio};
    let output = platform::run_hidden(Command::new("curl").args([
        "-fsSL",
        "--max-time",
        "20",
        "https://windows.php.net/downloads/releases/releases.json",
    ]))
    .stdin(Stdio::null())
    .stderr(Stdio::null())
    .output();
    match output {
        Ok(out) if out.status.success() => {
            match String::from_utf8(out.stdout) {
                Ok(text) => catalog::php_from_releases_json(&text),
                Err(_) => Vec::new(),
            }
        }
        _ => Vec::new(),
    }
}

fn php_first_port(ver: &str, base: u16) -> u16 {
    let mut parts = ver.split('.');
    let major: u16 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let minor: u16 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    base.saturating_add((major * 10 + minor) * 10)
}

fn default_host(path: &str) -> String {
    let mut dir = PathBuf::from(path.trim());
    let mut name = dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_lowercase();
    if matches!(name.as_str(), "public" | "www" | "htdocs" | "web") {
        if let Some(parent) = dir.parent() {
            dir = parent.to_path_buf();
            name = dir
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_lowercase();
        }
    }
    let slug: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let slug = slug.trim_matches('-');
    if slug.is_empty() {
        String::new()
    } else {
        format!("{slug}.test")
    }
}

fn ensure_free(port: u16) -> Result<(), String> {
    std::net::TcpListener::bind(("127.0.0.1", port))
        .map(|_| ())
        .map_err(|e| format!("127.0.0.1:{port} is not available: {e}"))
}

fn status_dot(ui: &mut Ui, color: egui::Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(8.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 3.5, color);
}

#[allow(clippy::too_many_arguments)]
fn kind_card(
    ui: &mut Ui,
    p: &Palette,
    kind: Kind,
    installed: &[String],
    releases: &[Release],
    job: Option<&Job>,
    confirm: Option<&(Kind, String)>,
    ext_open: Option<&str>,
    restart: &[String],
    paths: &EnvPaths,
    php_port_base: u16,
    mysql_port: u16,
) -> Vec<Action> {
    let mut actions = Vec::new();
    card(ui, p, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                card_title(ui, kind.label(), kind_hint(kind), p);
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let busy = job.filter(|j| j.kind == kind);
                if let Some(job) = busy {
                    ui.label(
                        RichText::new(format!("{}: {}", job.version, job.progress))
                            .color(p.muted)
                            .size(10.5),
                    );
                } else {
                    let available: Vec<&Release> = releases
                        .iter()
                        .filter(|r| r.kind == kind && !installed.iter().any(|v| v == &r.version))
                        .collect();
                    ui.push_id(("install", kind.slug()), |ui| {
                        egui::ComboBox::from_id_salt("version")
                            .selected_text("Install version")
                            .width(150.0)
                            .show_ui(ui, |ui| {
                                for rel in &available {
                                    if ui.selectable_label(false, &rel.version).clicked() {
                                        actions.push(Action::Install((*rel).clone()));
                                    }
                                }
                                if available.is_empty() {
                                    ui.label(RichText::new("All known versions installed").color(p.faint).size(10.5));
                                }
                            });
                    });
                }
            });
        });
        ui.add_space(8.0);
        if installed.is_empty() {
            ui.label(RichText::new("Not installed").color(p.faint).size(11.0));
            return;
        }
        for ver in installed {
            ui.horizontal(|ui| {
                status_dot(ui, p.success);
                ui.label(RichText::new(ver).color(p.text).size(12.0).strong());
                match kind {
                    Kind::Php => {
                        let first = php_first_port(ver, php_port_base);
                        ui.label(
                            RichText::new(format!("ports {first}-{}", first + 3))
                                .color(p.faint)
                                .size(10.5),
                        );
                    }
                    Kind::Mysql => {
                        ui.label(
                            RichText::new(format!("port {mysql_port}"))
                                .color(p.faint)
                                .size(10.5),
                        );
                    }
                    _ => {}
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some((k, v)) = confirm.filter(|(k, v)| k == &kind && v == ver) {
                        if action_button(ui, "Remove", Icon::Trash, true, p, true).clicked() {
                            actions.push(Action::Uninstall(*k, v.clone()));
                        }
                        if ghost_button(ui, "Cancel", Icon::Close, p).clicked() {
                            actions.push(Action::CancelConfirm);
                        }
                    } else if ghost_button(ui, "Uninstall", Icon::Trash, p).clicked() {
                        actions.push(Action::AskUninstall(kind, ver.clone()));
                    }
                    if kind == Kind::Php {
                        if ghost_button(ui, "Extensions", Icon::Layers, p).clicked() {
                            actions.push(Action::ToggleExtensions(ver.clone()));
                        }
                        if ghost_button(ui, "php.ini", Icon::FileText, p).clicked() {
                            actions.push(Action::OpenIni(ver.clone()));
                        }
                    }
                });
            });
            if kind == Kind::Php && ext_open == Some(ver.as_str()) {
                let ini = paths.app_dir(Kind::Php, ver).join("php.ini");
                match fs::read_to_string(&ini) {
                    Ok(text) => {
                        let ext_dir = paths.app_dir(Kind::Php, ver).join("ext");
                        let list = phpini::extensions(&text);
                        ui.indent(("extensions", ver), |ui| {
                            if list.is_empty() {
                                ui.label(RichText::new("No extensions listed in php.ini").color(p.faint).size(10.5));
                            }
                            for (name, enabled) in list {
                                if !ext_dir.join(format!("php_{name}.dll")).is_file() {
                                    continue;
                                }
                                let mut on = enabled;
                                if ui.checkbox(&mut on, &name).changed() {
                                    actions.push(Action::ToggleExt {
                                        version: ver.clone(),
                                        name,
                                        on,
                                    });
                                }
                            }
                        });
                    }
                    Err(e) => {
                        ui.label(
                            RichText::new(format!("Could not read php.ini: {e}"))
                                .color(p.danger)
                                .size(10.5),
                        );
                    }
                }
            }
            if kind == Kind::Php && restart.contains(ver) {
                ui.label(RichText::new("restart PHP to apply").color(p.warning).size(10.0));
            }
        }
    });
    actions
}

fn kind_hint(kind: Kind) -> &'static str {
    match kind {
        Kind::Php => "CLI, php-cgi and php.ini per version",
        Kind::Apache => "Local web server",
        Kind::Mysql => "One data directory per version",
        Kind::Composer => "Dependency manager",
        Kind::Mkcert => "Local HTTPS certificates",
    }
}

#[cfg(test)]
mod tests {
    use super::default_host;

    #[test]
    fn host_from_folder() {
        assert_eq!(default_host("D:/laragon/www/tisera-pembeli"), "tisera-pembeli.test");
        assert_eq!(default_host("D:/x/My App/public"), "my-app.test");
        assert_eq!(default_host("  "), "");
    }
}
