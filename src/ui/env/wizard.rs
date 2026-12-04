//! Environment > Import: sites, PHP settings and databases from Laragon, FlyEnv, Herd or a
//! running MySQL. Nothing is preselected and nothing is written before "Apply".

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use eframe::egui::{self, RichText, Ui};

use super::super::icons::Icon;
use super::super::theme::Palette;
use super::super::{action_button, badge, browse, card, card_title, ghost_button};
use super::platform::{Pick, PickJob};
use super::fetch::JobMsg;
use super::import::db::{self, DbSource};
use super::import::{self, flyenv, herd, laragon, Found};
use super::sites::{Site, Web};
use super::{engines, EnvState, Kind, Release};

#[derive(Clone, Copy, PartialEq)]
enum Step {
    Detect,
    Sites,
    Php,
    Databases,
    Summary,
    Apply,
}

#[derive(Clone, Copy, PartialEq)]
enum DbPick {
    Skip,
    Datadir(usize),
    Running,
}

struct Row {
    site: Site,
    nginx: bool,
    pick: bool,
    php: String,
}

struct DbRow {
    name: String,
    pick: bool,
    overwrite: bool,
}

pub(super) struct Wizard {
    step: Step,
    laragon_dir: String,
    dir_pick: PickJob,
    found: Vec<Found>,
    source: Option<Found>,
    rows: Vec<Row>,
    apache_only: bool,
    php_notes: Vec<String>,
    db_pick: DbPick,
    bin: Option<PathBuf>,
    host: String,
    port: String,
    user: String,
    password: String,
    dbs: Vec<DbRow>,
    list_rx: Option<Receiver<Result<Vec<String>, String>>>,
    target_pw: String,
    /// The glint database server that receives the import; `None` = the first installed one.
    target: Option<Kind>,
    report: Vec<String>,
    import_rx: Option<Receiver<JobMsg>>,
    temp_cnf: Option<PathBuf>,
    error: Option<String>,
}

impl Wizard {
    pub(super) fn new() -> Self {
        let mut w = Self {
            step: Step::Detect,
            laragon_dir: String::new(),
            dir_pick: PickJob::default(),
            found: Vec::new(),
            source: None,
            rows: Vec::new(),
            apache_only: true,
            php_notes: Vec::new(),
            db_pick: DbPick::Skip,
            bin: None,
            host: String::from("127.0.0.1"),
            port: String::from("3306"),
            user: String::from("root"),
            password: String::new(),
            dbs: Vec::new(),
            list_rx: None,
            target_pw: String::new(),
            target: None,
            report: Vec::new(),
            import_rx: None,
            temp_cnf: None,
            error: None,
        };
        w.detect();
        w
    }

    /// Reads Laragon (C:\laragon, D:\laragon, or the typed folder), FlyEnv and Herd; never
    /// writes there.
    fn detect(&mut self) {
        let mut candidates = vec![PathBuf::from(r"C:\laragon"), PathBuf::from(r"D:\laragon")];
        if !self.laragon_dir.trim().is_empty() {
            candidates.insert(0, PathBuf::from(self.laragon_dir.trim()));
        }
        self.found = laragon::detect(&candidates)
            .into_iter()
            .chain(flyenv::detect(Path::new(r"C:\Program Files\FlyEnv-Data")))
            .chain(herd::default_root().and_then(|root| herd::detect(&root)))
            .collect();
    }

    fn use_source(&mut self, found: Option<Found>, installed_php: &[String], active_php: Option<&str>) {
        self.rows = found
            .iter()
            .flat_map(|f| f.sites.iter().map(move |s| (s, f.nginx_only.contains(&s.host))))
            .map(|(site, nginx)| Row {
                php: installed_php
                    .iter()
                    .rev()
                    .find(|v| series_of(v) == site.php)
                    .map(String::as_str)
                    .or(active_php)
                    .unwrap_or("")
                    .to_string(),
                site: site.clone(),
                nginx,
                pick: false,
            })
            .collect();
        self.db_pick = if found.is_some() { DbPick::Skip } else { DbPick::Running };
        self.source = found;
        self.step = if self.source.is_some() { Step::Sites } else { Step::Databases };
    }

    fn visible(&self, row: &Row) -> bool {
        !(self.apache_only && row.nginx)
    }

    /// `scratch` (`<root>/tmp`) receives the datadir copy a `Datadir` import runs on.
    fn db_source(&self, scratch: PathBuf) -> Option<DbSource> {
        let bin = self.bin.clone()?;
        match self.db_pick {
            DbPick::Skip => None,
            DbPick::Datadir(i) => Some(DbSource::Datadir {
                bin,
                datadir: self.source.as_ref()?.datadirs.get(i)?.clone(),
                scratch,
            }),
            DbPick::Running => Some(DbSource::Running {
                bin,
                host: self.host.trim().to_string(),
                port: self.port.trim().parse().ok()?,
                user: self.user.trim().to_string(),
                password: self.password.clone(),
            }),
        }
    }
}

impl Drop for Wizard {
    fn drop(&mut self) {
        if let Some(cnf) = &self.temp_cnf {
            let _ = fs::remove_file(cnf);
        }
    }
}

fn series_of(version: &str) -> String {
    version.split('.').take(2).collect::<Vec<_>>().join(".")
}

fn muted(ui: &mut Ui, p: &Palette, text: impl Into<String>) {
    ui.label(RichText::new(text.into()).color(p.muted).size(11.0));
}

impl EnvState {
    pub(super) fn wizard_tick(&mut self) -> bool {
        let Some(w) = self.wizard.as_mut() else {
            return false;
        };
        if let Some(rx) = &w.list_rx {
            match rx.try_recv() {
                Ok(Ok(names)) => {
                    w.dbs = names
                        .into_iter()
                        .map(|name| DbRow { name, pick: false, overwrite: false })
                        .collect();
                    w.list_rx = None;
                    w.error = None;
                }
                Ok(Err(e)) => {
                    w.error = Some(e);
                    w.list_rx = None;
                }
                Err(TryRecvError::Disconnected) => w.list_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        let mut done = false;
        if let Some(rx) = &w.import_rx {
            loop {
                match rx.try_recv() {
                    Ok(JobMsg::Progress(line)) => w.report.push(line),
                    Ok(JobMsg::Done(result)) => {
                        w.report.push(match result {
                            Ok(_) => String::from("database import finished"),
                            Err(e) => format!("database import finished with errors: {e}"),
                        });
                        done = true;
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        done = true;
                        break;
                    }
                }
            }
        }
        if done {
            w.import_rx = None;
            if let Some(cnf) = w.temp_cnf.take() {
                let _ = fs::remove_file(cnf);
            }
        }
        w.list_rx.is_some() || w.import_rx.is_some()
    }

    fn install_release(&mut self, rel: Release) -> Result<(), String> {
        if self.job.is_some() {
            return Err(String::from("Another install is running"));
        }
        self.start_install(rel)
    }

    /// Installed MySQL-compatible servers, MySQL first.
    fn sql_kinds(&self) -> Vec<Kind> {
        Kind::ALL.into_iter().filter(|k| engines::sql(*k).is_some() && self.is_installed(*k)).collect()
    }

    /// The server (and its active version) the wizard imports into.
    fn sql_target(&self, w: &Wizard) -> Option<(Kind, String)> {
        let kinds = self.sql_kinds();
        let kind = w.target.filter(|k| kinds.contains(k)).or_else(|| kinds.first().copied())?;
        Some((kind, self.active(kind)?))
    }

    /// A glint install whose `mysql`/`mysqldump` can read the source.
    fn sql_tools(&self) -> Option<PathBuf> {
        let kind = *self.sql_kinds().first()?;
        Some(self.paths.app_dir(kind, &self.active(kind)?))
    }

    pub(super) fn show_wizard(&mut self, ui: &mut Ui, p: &Palette) {
        let Some(mut w) = self.wizard.take() else {
            return;
        };
        let mut close = false;
        let installed_php = self.installed.get(&Kind::Php).cloned().unwrap_or_default();
        card(ui, p, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let steps = ["Detect", "Sites", "PHP", "Databases", "Summary", "Apply"];
                let at = w.step as usize;
                ui.vertical(|ui| card_title(ui, "Import", &format!("Step {} of 6: {}", at + 1, steps[at]), p));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if w.import_rx.is_none() && ghost_button(ui, "Close", Icon::Close, p).clicked() {
                        close = true;
                    }
                });
            });
            ui.add_space(8.0);
            match w.step {
                Step::Detect => self.wizard_detect(ui, p, &mut w, &installed_php),
                Step::Sites => wizard_sites(ui, p, &mut w, &installed_php, &self.sites),
                Step::Php => self.wizard_php(ui, p, &mut w, &installed_php),
                Step::Databases => self.wizard_dbs(ui, p, &mut w),
                Step::Summary => self.wizard_summary(ui, p, &mut w),
                Step::Apply => {
                    for line in &w.report {
                        muted(ui, p, line.clone());
                    }
                    if w.import_rx.is_some() {
                        muted(ui, p, "importing…");
                    }
                }
            }
            if let Some(e) = &w.error {
                ui.add_space(6.0);
                ui.label(RichText::new(e).color(p.danger).size(11.0));
            }
        });
        ui.add_space(12.0);
        if !close {
            self.wizard = Some(w);
        }
    }

    fn wizard_detect(&mut self, ui: &mut Ui, p: &Palette, w: &mut Wizard, installed_php: &[String]) {
        if w.found.is_empty() {
            muted(ui, p, "No Laragon, FlyEnv or Herd found.");
        }
        let mut chosen = None;
        for (i, f) in w.found.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(f.kind).color(p.text).font(crate::ui::theme::bold(12.0)));
                muted(
                    ui,
                    p,
                    format!(
                        "{} — {} sites, {} PHP, {} MySQL data dirs",
                        f.root.display(),
                        f.sites.len(),
                        f.php_bins.len(),
                        f.datadirs.len()
                    ),
                );
                if action_button(ui, "Use", Icon::Check, false, p, true).clicked() {
                    chosen = Some(i);
                }
            });
        }
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::TextEdit::singleline(&mut w.laragon_dir).hint_text(r"Laragon folder, e.g. E:\laragon").desired_width(260.0));
            match browse(ui, p, &mut w.dir_pick, Pick::Folder { title: "Laragon folder" }, &mut w.laragon_dir) {
                Ok(true) => w.detect(),
                Ok(false) => {}
                Err(e) => w.error = Some(e),
            }
            if ghost_button(ui, "Detect again", Icon::Refresh, p).clicked() {
                w.detect();
            }
            if ghost_button(ui, "Other system (running MySQL)", Icon::Database, p).clicked() {
                w.bin = self.sql_tools();
                w.use_source(None, installed_php, None);
            }
        });
        muted(ui, p, "Other system imports databases only; add its sites on the Sites page.");
        if let Some(i) = chosen {
            let found = w.found[i].clone();
            w.use_source(Some(found), installed_php, self.active(Kind::Php).as_deref());
        }
    }

    fn wizard_php(&mut self, ui: &mut Ui, p: &Palette, w: &mut Wizard, installed_php: &[String]) {
        let bins = w.source.as_ref().map(|f| f.php_bins.clone()).unwrap_or_default();
        if bins.is_empty() {
            muted(ui, p, "No PHP found in the source.");
        }
        let mut seen = Vec::new();
        // Newest build per series; Laragon often keeps two 8.3.x folders.
        for bin in bins.into_iter().rev() {
            let Some(series) = import::series(&bin) else { continue };
            if seen.contains(&series) {
                continue;
            }
            seen.push(series.clone());
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("PHP {series}")).color(p.text).font(crate::ui::theme::bold(12.0)));
                muted(ui, p, bin.display().to_string());
                let target = installed_php.iter().rev().find(|v| series_of(v) == series).cloned();
                match target {
                    Some(ver) => {
                        if ghost_button(ui, &format!("Copy settings to {ver}"), Icon::Copy, p).clicked() {
                            let note = copy_php_settings(&bin, &self.paths.app_dir(Kind::Php, &ver));
                            if !self.restart.contains(&ver) {
                                self.restart.push(ver.clone());
                            }
                            w.php_notes.push(format!("PHP {ver}: {note}"));
                        }
                    }
                    None => match self.job_status(Kind::Php) {
                        Some(status) => muted(ui, p, format!("installing {status}")),
                        None => {
                            let rel = self
                                .releases
                                .iter()
                                .find(|r| r.kind == Kind::Php && series_of(&r.version) == series)
                                .cloned();
                            match rel {
                                Some(rel) => {
                                    if action_button(ui, &format!("Install PHP {}", rel.version), Icon::Download, false, p, true)
                                        .clicked()
                                    {
                                        if let Err(e) = self.install_release(rel) {
                                            w.error = Some(e);
                                        }
                                    }
                                }
                                None => muted(ui, p, "no glint build for this series"),
                            }
                        }
                    },
                }
            });
        }
        for note in &w.php_notes {
            muted(ui, p, note.clone());
        }
        nav(ui, p, w, Step::Sites, Step::Databases);
    }

    fn wizard_dbs(&mut self, ui: &mut Ui, p: &Palette, w: &mut Wizard) {
        let (datadirs, bins) = w
            .source
            .as_ref()
            .map(|f| (f.datadirs.clone(), f.mysql_bins.clone()))
            .unwrap_or_default();
        let mut pick = w.db_pick;
        ui.horizontal_wrapped(|ui| {
            ui.radio_value(&mut pick, DbPick::Skip, "Skip databases");
            for (i, dir) in datadirs.iter().enumerate() {
                let ver = db::datadir_version(dir).unwrap_or_else(|| String::from("unknown version"));
                ui.radio_value(&mut pick, DbPick::Datadir(i), format!("{} ({ver})", dir.display()));
            }
            ui.radio_value(&mut pick, DbPick::Running, "Running server");
        });
        if w.source.as_ref().is_some_and(|f| f.kind == "Herd") {
            muted(ui, p, "Herd databases are dumped from the running Herd Pro service: start it in Herd and enter the port Herd shows.");
        }
        if pick != w.db_pick {
            w.db_pick = pick;
            w.dbs.clear();
            w.error = None;
            w.bin = match pick {
                DbPick::Datadir(i) => db::datadir_version(&datadirs[i]).and_then(|v| db::match_binary(&v, &bins)),
                DbPick::Running => self.sql_tools(),
                DbPick::Skip => None,
            };
        }
        let mut can_list = w.db_pick != DbPick::Skip;
        if let DbPick::Datadir(i) = w.db_pick {
            if db::datadir_in_use(&datadirs[i]) {
                ui.label(RichText::new("This data dir is in use; stop the source MySQL first.").color(p.warning).size(11.0));
                can_list = false;
            }
        }
        if w.db_pick == DbPick::Running {
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut w.host).desired_width(110.0));
                ui.add(egui::TextEdit::singleline(&mut w.port).desired_width(60.0));
                ui.add(egui::TextEdit::singleline(&mut w.user).desired_width(90.0));
                ui.add(egui::TextEdit::singleline(&mut w.password).password(true).hint_text("password").desired_width(140.0));
            });
        }
        if w.db_pick != DbPick::Skip {
            let mut options = bins.clone();
            for kind in self.sql_kinds() {
                if let Some(ver) = self.active(kind) {
                    options.push(self.paths.app_dir(kind, &ver));
                }
            }
            ui.horizontal(|ui| {
                muted(ui, p, "Source tools");
                let label = w.bin.as_ref().map_or(String::from("choose a MySQL folder"), |b| b.display().to_string());
                egui::ComboBox::from_id_salt("import-bin").selected_text(label).show_ui(ui, |ui| {
                    for b in options {
                        let text = b.display().to_string();
                        ui.selectable_value(&mut w.bin, Some(b), text);
                    }
                });
            });
            if matches!(w.db_pick, DbPick::Datadir(_)) {
                ui.label(
                    RichText::new("The data dir is copied first (needs free space for one copy) and the temporary mysqld runs on the copy, so the original is never modified. Use the same MySQL version that created it.")
                        .color(p.warning)
                        .size(10.5),
                );
            }
            ui.horizontal(|ui| {
                if w.list_rx.is_some() {
                    muted(ui, p, "listing databases…");
                } else if action_button(ui, "List databases", Icon::Database, false, p, can_list && w.bin.is_some()).clicked() {
                    if let Some(src) = w.db_source(self.paths.root.join("tmp")) {
                        let (tx, rx) = mpsc::channel();
                        std::thread::spawn(move || {
                            let _ = tx.send(db::list_databases(&src));
                        });
                        w.list_rx = Some(rx);
                    }
                }
            });
            for row in &mut w.dbs {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut row.pick, &row.name);
                    ui.checkbox(&mut row.overwrite, "overwrite if it exists");
                });
            }
            if w.dbs.iter().any(|d| d.pick) {
                let kinds = self.sql_kinds();
                let target = self.sql_target(w).map(|(kind, _)| kind);
                ui.horizontal(|ui| {
                    muted(ui, p, "Import into");
                    for kind in &kinds {
                        if ui.radio(target == Some(*kind), kind.label()).clicked() {
                            w.target = Some(*kind);
                        }
                    }
                    if kinds.is_empty() {
                        muted(ui, p, "install MySQL or MariaDB first");
                    }
                });
                ui.horizontal(|ui| {
                    muted(ui, p, format!("glint {} root password", target.map_or("database", Kind::label)));
                    ui.add(egui::TextEdit::singleline(&mut w.target_pw).password(true).desired_width(160.0));
                });
            }
        }
        let back = if w.source.is_some() { Step::Php } else { Step::Detect };
        nav(ui, p, w, back, Step::Summary);
    }

    fn wizard_summary(&mut self, ui: &mut Ui, p: &Palette, w: &mut Wizard) {
        let sites: Vec<&Row> = w.rows.iter().filter(|r| r.pick && w.visible(r)).collect();
        let dbs: Vec<&DbRow> = w.dbs.iter().filter(|d| d.pick).collect();
        muted(ui, p, format!("{} sites (one hosts-file update, Windows asks for permission)", sites.len()));
        for r in &sites {
            muted(ui, p, format!("  {} → PHP {}", r.site.host, r.php));
        }
        muted(ui, p, format!("{} databases", dbs.len()));
        for d in &dbs {
            muted(ui, p, format!("  {}{}", d.name, if d.overwrite { " (overwrite)" } else { "" }));
        }
        let target = self.sql_target(w);
        let mysql_up = target.as_ref().is_some_and(|(kind, ver)| self.version_running(*kind, ver));
        if !dbs.is_empty() && !mysql_up {
            let label = target.as_ref().map_or("MySQL or MariaDB", |(kind, _)| kind.label());
            ui.label(RichText::new(format!("Start glint's {label} before applying the database import.")).color(p.warning).size(11.0));
        }
        let ready = !sites.is_empty() || (!dbs.is_empty() && mysql_up);
        let (mut back, mut apply) = (false, false);
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            back = ghost_button(ui, "Back", Icon::ArrowLeft, p).clicked();
            apply = ready && action_button(ui, "Apply", Icon::Check, false, p, true).clicked();
        });
        if back {
            w.step = Step::Databases;
        } else if apply {
            self.wizard_apply(w);
        }
    }

    fn wizard_apply(&mut self, w: &mut Wizard) {
        w.step = Step::Apply;
        let new: Vec<Site> = w
            .rows
            .iter()
            .filter(|r| r.pick && w.visible(r))
            .filter(|r| !self.sites.iter().any(|s| s.host == r.site.host))
            // A source site that only Nginx served stays on Nginx when glint has one.
            .map(|r| Site { php: r.php.clone(), web: if r.nginx && self.is_installed(Kind::Nginx) { Web::Nginx } else { Web::Apache }, ..r.site.clone() })
            .collect();
        if !new.is_empty() {
            let count = new.len();
            self.sites.extend(new);
            w.report.push(match self.commit_sites() {
                Ok(()) => format!("added {count} sites"),
                Err(e) => format!("sites saved, but: {e}"),
            });
        }
        let dbs: Vec<String> = w.dbs.iter().filter(|d| d.pick).map(|d| d.name.clone()).collect();
        if dbs.is_empty() {
            return;
        }
        let overwrite = w.dbs.iter().filter(|d| d.pick && d.overwrite).map(|d| d.name.clone()).collect();
        let (Some(src), Some((kind, ver))) = (w.db_source(self.paths.root.join("tmp")), self.sql_target(w)) else {
            w.report.push(String::from("database import skipped: choose the source tools and install MySQL or MariaDB"));
            return;
        };
        let port = engines::sql(kind).map_or(0, |sql| self.port(sql.port));
        let cnf = std::env::temp_dir().join(format!("glint-import-{}.cnf", std::process::id()));
        let text = db::client_cnf("root", &std::mem::take(&mut w.target_pw), "127.0.0.1", port);
        w.password.clear();
        if let Err(e) = fs::write(&cnf, text) {
            w.report.push(format!("database import skipped: could not write {}: {e}", cnf.display()));
            return;
        }
        w.temp_cnf = Some(cnf.clone());
        w.import_rx = Some(db::spawn_import(src, dbs, self.paths.app_dir(kind, &ver), cnf, overwrite));
    }
}

fn wizard_sites(ui: &mut Ui, p: &Palette, w: &mut Wizard, installed_php: &[String], existing: &[Site]) {
    ui.horizontal(|ui| {
        ui.checkbox(&mut w.apache_only, "Apache only");
        if ghost_button(ui, "Select all", Icon::Check, p).clicked() {
            let apache_only = w.apache_only;
            for row in w.rows.iter_mut().filter(|r| !(apache_only && r.nginx)) {
                row.pick = true;
            }
        }
        if ghost_button(ui, "Select none", Icon::Close, p).clicked() {
            for row in &mut w.rows {
                row.pick = false;
            }
        }
    });
    let shown = w.rows.iter().filter(|r| w.visible(r)).count();
    muted(ui, p, format!("{shown} of {} sites shown", w.rows.len()));
    egui::ScrollArea::vertical().id_salt("import-sites").max_height(320.0).show(ui, |ui| {
        let apache_only = w.apache_only;
        for (i, row) in w.rows.iter_mut().enumerate() {
            if apache_only && row.nginx {
                continue;
            }
            ui.horizontal(|ui| {
                let taken = existing.iter().any(|s| s.host == row.site.host);
                ui.add_enabled(!taken, egui::Checkbox::new(&mut row.pick, &row.site.host));
                if row.nginx {
                    badge(ui, "nginx", p.warning_fill, p);
                }
                if taken {
                    muted(ui, p, "already in glint");
                }
                egui::ComboBox::from_id_salt(("import-php", i))
                    .selected_text(if row.php.is_empty() { "PHP?" } else { row.php.as_str() })
                    .width(90.0)
                    .show_ui(ui, |ui| {
                        for v in installed_php {
                            ui.selectable_value(&mut row.php, v.clone(), v);
                        }
                    });
                muted(ui, p, format!("source PHP {} — {}", row.site.php, row.site.root.display()));
            });
        }
    });
    if w.rows.iter().any(|r| r.pick && r.php.is_empty()) {
        ui.label(RichText::new("Install a PHP version first (next step), then pick it per site.").color(p.warning).size(11.0));
    }
    nav(ui, p, w, Step::Detect, Step::Php);
}

fn nav(ui: &mut Ui, p: &Palette, w: &mut Wizard, back: Step, next: Step) {
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        if ghost_button(ui, "Back", Icon::ArrowLeft, p).clicked() {
            w.step = back;
        }
        if action_button(ui, "Next", Icon::ArrowRight, false, p, true).clicked() {
            w.step = next;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Read-only: detects this machine's Laragon/FlyEnv and builds the wizard rows.
    #[test]
    #[ignore]
    fn real_detect() {
        let mut w = Wizard::new();
        for f in w.found.clone() {
            let ver: Vec<String> = f.datadirs.iter().map(|d| format!("{:?}", db::datadir_version(d))).collect();
            println!(
                "{} at {}: {} sites ({} nginx-only), php {:?}, mysql bins {}, datadirs {:?} versions {:?}",
                f.kind,
                f.root.display(),
                f.sites.len(),
                f.nginx_only.len(),
                f.php_bins.iter().filter_map(|b| import::series(b)).collect::<Vec<_>>(),
                f.mysql_bins.len(),
                f.datadirs,
                ver
            );
            w.use_source(Some(f), &[String::from("8.3.37"), String::from("8.6.0")], Some("8.6.0"));
            let shown = w.rows.iter().filter(|r| w.visible(r)).count();
            println!("  rows {} shown with Apache only: {shown}; none picked: {}", w.rows.len(), w.rows.iter().all(|r| !r.pick));
            for r in w.rows.iter().take(3) {
                println!("  {} -> {} (source {})", r.site.host, r.php, r.site.php);
            }
        }
    }

    use super::super::import::herd::tests::{base, fixture};

    fn herd_wizard(base: &Path, installed: &[String]) -> Wizard {
        let found = herd::detect(&fixture(base)).unwrap();
        let mut w = Wizard::new();
        w.found = vec![found.clone()];
        let active = installed.last().map(String::as_str);
        w.use_source(Some(found), installed, active);
        w
    }

    /// Each Herd site maps to the newest glint PHP of its series, else the active one.
    #[test]
    fn herd_plan() {
        let base = base("plan");
        let installed = [String::from("8.3.30"), String::from("8.4.15")];
        let w = herd_wizard(&base, &installed);
        let plan: Vec<(&str, &str, &str, bool, bool)> =
            w.rows.iter().map(|r| (r.site.host.as_str(), r.site.php.as_str(), r.php.as_str(), r.site.ssl, w.visible(r))).collect();
        assert_eq!(
            plan,
            vec![
                ("api.test", "8.4", "8.4.15", false, true),
                ("blog.test", "8.4", "8.4.15", true, true),
                ("shop.test", "8.3", "8.3.30", false, true),
            ]
        );
        assert!(w.rows.iter().all(|r| !r.pick) && w.db_pick == DbPick::Skip && w.step == Step::Sites);
        let only_84 = herd_wizard(&base, &installed[1..]);
        assert!(only_84.rows.iter().all(|r| r.php == "8.4.15"));
        let _ = fs::remove_dir_all(base);
    }

    /// Every file and link of `dir`, with contents, hashed without following links.
    fn tree_hash(dir: &Path) -> (usize, u64) {
        use std::hash::{Hash, Hasher};
        fn walk(dir: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
            let mut entries: Vec<PathBuf> = fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).collect();
            entries.sort();
            for path in entries {
                let meta = fs::symlink_metadata(&path).unwrap();
                if meta.file_type().is_symlink() {
                    out.push((path.clone(), fs::read_link(&path).unwrap().to_string_lossy().into_owned().into_bytes()));
                } else if meta.is_dir() {
                    out.push((path.clone(), Vec::new()));
                    walk(&path, out);
                } else {
                    out.push((path.clone(), fs::read(&path).unwrap()));
                }
            }
        }
        let mut items = Vec::new();
        walk(dir, &mut items);
        let mut h = std::collections::hash_map::DefaultHasher::new();
        items.hash(&mut h);
        (items.len(), h.finish())
    }

    /// Headless render: the Detect step lists Herd with its counts, the Sites step its sites.
    #[test]
    #[ignore]
    fn real_herd_wizard_render() {
        let (mut env, settings) = super::super::scratch::env("herd-ui", &[], &[]);
        let base = base("ui");
        let mut w = herd_wizard(&base, &[]);
        w.step = Step::Detect;
        let ctx = egui::Context::default();
        super::super::super::theme::install_fonts(&ctx);
        super::super::super::theme::apply(&ctx, &settings);
        let p = Palette::from_settings(&settings);
        let frame = |env: &mut EnvState| {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 900.0))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| env.show_wizard(ui, &p));
            out.textures_delta.clear();
            let mut text = String::new();
            for s in &out.shapes {
                if let egui::epaint::Shape::Text(t) = &s.shape {
                    text.push_str(&t.galley.job.text);
                    text.push('\n');
                }
            }
            text
        };
        env.wizard = Some(w);
        frame(&mut env);
        let detect = frame(&mut env);
        println!("--- Detect\n{detect}");
        assert!(detect.contains("Herd\n") && detect.contains("3 sites, 2 PHP, 0 MySQL data dirs"), "{detect}");
        env.wizard.as_mut().unwrap().step = Step::Sites;
        frame(&mut env);
        let sites = frame(&mut env);
        println!("--- Sites\n{sites}");
        for host in ["api.test", "blog.test", "shop.test"] {
            assert!(sites.contains(host), "{host}: {sites}");
        }
        assert!(sites.contains("3 of 3 sites shown") && sites.contains("source PHP 8.3"), "{sites}");
        env.wizard.as_mut().unwrap().step = Step::Databases;
        frame(&mut env);
        let dbs = frame(&mut env);
        println!("--- Databases\n{dbs}");
        assert!(dbs.contains("Running server") && dbs.contains("Herd Pro service"), "{dbs}");
        let _ = fs::remove_dir_all(base);
    }

    /// The import plan applied to a scratch glint root (APPDATA redirected; the hosts file is
    /// left alone because the new hosts count as applied): sites.tsv gets the Herd rows and the
    /// fixture Herd tree is byte-identical afterwards.
    #[test]
    #[ignore]
    fn real_herd_import() {
        let (mut env, _) = super::super::scratch::env("herd-import", &[], &[]);
        let config = super::super::super::config::config_dir();
        assert!(config.starts_with(super::super::scratch::root("herd-import")), "{}", config.display());
        let _ = fs::remove_file(env.sites_path());
        env.sites.clear();
        let base = base("import");
        let mut w = herd_wizard(&base, &[String::from("8.3.30"), String::from("8.4.15")]);
        let before = tree_hash(&base);
        for row in &mut w.rows {
            row.pick = true;
        }
        env.applied_hosts = w.rows.iter().map(|r| r.site.host.clone()).collect();
        env.wizard_apply(&mut w);
        println!("report: {:?}", w.report);
        let after = tree_hash(&base);
        println!("fixture tree: {} entries, hash before {:016x}, after {:016x}", before.0, before.1, after.1);
        assert_eq!(before, after);
        let (saved, error) = super::super::sites::load(&env.sites_path());
        assert!(error.is_none(), "{error:?}");
        let text = fs::read_to_string(env.sites_path()).unwrap();
        println!("sites.tsv:\n{text}");
        let rows: Vec<(&str, PathBuf, &str, bool)> = saved.iter().map(|s| (s.host.as_str(), s.root.clone(), s.php.as_str(), s.ssl)).collect();
        let api = w.rows[0].site.root.clone();
        assert_eq!(
            rows,
            vec![
                ("api.test", api, "8.4.15", false),
                ("blog.test", base.join("Herd").join("blog"), "8.4.15", true),
                ("shop.test", base.join("Herd").join("shop").join("public"), "8.3.30", false),
            ]
        );
        let _ = fs::remove_file(env.sites_path());
        let _ = fs::remove_dir_all(base);
    }

    /// The Browse buttons keep the site form and the import wizard inside the page width.
    #[test]
    #[ignore]
    fn real_path_fields_fit_width() {
        let (mut env, settings) = super::super::scratch::env("browse-ui", &[], &[]);
        let ctx = egui::Context::default();
        super::super::super::theme::install_fonts(&ctx);
        super::super::super::theme::apply(&ctx, &settings);
        let p = Palette::from_settings(&settings);
        env.begin_add_site();
        env.form.as_mut().unwrap().root = std::env::temp_dir().display().to_string();
        env.wizard = Some(Wizard::new());
        for w in [700.0f32, 800.0, 1000.0] {
            let (mut right, mut browse, mut over) = (0.0f32, 0, Vec::new());
            for _ in 0..3 {
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, 1400.0))), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        env.show_wizard(ui, &p);
                        env.show_sites(ui, &p);
                    });
                });
                out.textures_delta.clear();
                right = out.shapes.iter().map(|s| s.shape.visual_bounding_rect().right()).filter(|x| x.is_finite()).fold(0.0, f32::max);
                browse = out.shapes.iter().filter(|s| matches!(&s.shape, egui::epaint::Shape::Text(t) if t.galley.job.text == "Browse")).count();
                over = out
                    .shapes
                    .iter()
                    .filter_map(|s| match &s.shape {
                        egui::epaint::Shape::Text(t) if s.shape.visual_bounding_rect().right() > w + 0.5 => Some(t.galley.job.text.clone()),
                        _ => None,
                    })
                    .collect::<Vec<_>>();
            }
            println!("width {w}: rightmost shape at {right}, {browse} Browse buttons");
            // Laragon folder, site folder, document root.
            assert_eq!(browse, 3, "width {w}");
            // A full-width card's hard shadow sticks out DEPTH past it (the page margin covers it).
            assert!(right <= w + super::super::super::theme::DEPTH + 0.5, "width {w}: content reaches {right}; text past the edge: {over:?}");
        }
    }
}

/// Copies enabled extensions and a few limits from the source php.ini; lists missing DLLs.
fn copy_php_settings(src_dir: &Path, dst_dir: &Path) -> String {
    let src = match fs::read_to_string(src_dir.join("php.ini")) {
        Ok(text) => text,
        Err(e) => return format!("could not read the source php.ini: {e}"),
    };
    let dst_ini = dst_dir.join("php.ini");
    let dst = match fs::read_to_string(&dst_ini) {
        Ok(text) => text,
        Err(e) => return format!("could not read {}: {e}", dst_ini.display()),
    };
    let (text, skipped) = import::copy_ini_settings(&src, &dst, &dst_dir.join("ext"));
    if let Err(e) = fs::write(&dst_ini, text) {
        return format!("could not write {}: {e}", dst_ini.display());
    }
    if skipped.is_empty() {
        String::from("settings copied; restart PHP to apply")
    } else {
        format!("settings copied; skipped (no DLL): {}", skipped.join(", "))
    }
}
