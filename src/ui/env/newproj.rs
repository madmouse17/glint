//! "New project" on the Sites page: a project folder from a template (Laravel, CodeIgniter 4,
//! WordPress, Vite, an empty PHP app or a Git clone), made with glint's tools on PATH as the
//! site terminal has them, then added as a site the way the site form adds one.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use eframe::egui::{self, RichText, Ui};

use super::super::icons::Icon;
use super::super::theme::Palette;
use super::super::{action_button, card, card_title, ghost_button};
use super::octane::Task;
use super::paths::Kind;
use super::sites::{self, Proxy, Site, Web};
use super::svc::svc_key;
use super::{dbtools, dotenv, framework, platform, siteprocs, sitetools, EnvState};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Template {
    Laravel,
    Ci4,
    WordPress,
    Vite,
    EmptyPhp,
    Git,
}

impl Template {
    pub const ALL: [Self; 6] = [Self::Laravel, Self::Ci4, Self::WordPress, Self::Vite, Self::EmptyPhp, Self::Git];

    pub fn label(self) -> &'static str {
        match self {
            Self::Laravel => "Laravel",
            Self::Ci4 => "CodeIgniter 4",
            Self::WordPress => "WordPress",
            Self::Vite => "Vite",
            Self::EmptyPhp => "Empty PHP",
            Self::Git => "Git clone",
        }
    }
}

pub const VITE_FLAVORS: [&str; 4] = ["vanilla", "react", "vue", "svelte"];
pub const WORDPRESS_ZIP: &str = "https://wordpress.org/latest.zip";

/// A folder name that is also safe unquoted on a `cmd`/`sh` command line and in a host name.
pub fn valid_name(name: &str) -> Result<(), String> {
    let ok_bytes = name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.'));
    if name.is_empty() || name.len() > 64 || !ok_bytes || !name.as_bytes()[0].is_ascii_alphanumeric() || name.ends_with('.') {
        return Err(format!("\"{name}\": use 1–64 lowercase letters, digits, -, _ or ., starting with a letter or digit"));
    }
    let stem = name.split('.').next().unwrap_or(name);
    let device = matches!(stem, "con" | "prn" | "aux" | "nul") || (stem.len() == 4 && (stem.starts_with("com") || stem.starts_with("lpt")) && stem.as_bytes()[3].is_ascii_digit());
    if device {
        return Err(format!("\"{name}\" is a reserved device name on Windows"));
    }
    Ok(())
}

/// A clone URL without characters `cmd` or `sh` would read (`&`, `%`, `$`, quotes, spaces).
pub fn valid_git_url(url: &str) -> Result<(), String> {
    if url.is_empty() || url.starts_with('-') || !url.bytes().all(|b| b.is_ascii_alphanumeric() || b"/:._-@~+".contains(&b)) {
        return Err(String::from("Enter a Git URL such as https://github.com/user/repo.git (letters, digits and / : . _ - @ ~ + only)"));
    }
    Ok(())
}

/// Is `name` a program in one of the PATH dirs? Windows also tries `.exe`, `.cmd` and `.bat`.
pub fn on_path(path: &OsStr, name: &str) -> bool {
    let exts: &[&str] = if cfg!(windows) { &[".exe", ".cmd", ".bat"] } else { &[""] };
    std::env::split_paths(path).any(|dir| exts.iter().any(|ext| dir.join(format!("{name}{ext}")).is_file()))
}

/// What a missing tool is and where to get it.
fn missing(tool: &str) -> String {
    match tool {
        "php" => String::from("PHP is not installed: install it on the Environment page"),
        "composer" => String::from("Composer is not installed: install it on the Environment page"),
        "npm" => String::from("Node.js (npm) is not installed: install it on the Environment page"),
        "bun" => String::from("Bun is not installed: install it on the Environment page"),
        "git" => String::from("Git is not on PATH: install Git for this system (git-scm.com), then restart glint"),
        other => format!("{other} is not on PATH"),
    }
}

/// The site a finished project folder becomes: a PHP framework (or plain PHP) is a PHP site
/// with its document root, a JS app without PHP is a proxy site to its dev server (the second
/// value is the command for its site process), anything else is served as files.
pub fn site_for(dir: &Path, host: &str, php: &str, web: Web) -> (Site, Option<String>) {
    let fw = framework::detect(dir);
    let dev = if matches!(fw, None | Some(framework::Framework::Static)) { framework::dev_server(dir) } else { None };
    let site = |root: PathBuf, php: &str, proxy: Option<Proxy>| Site { host: host.to_string(), root, php: php.to_string(), ssl: false, web, proxy, worker: false };
    match dev {
        // Vite 6+ answers 403 to host names it does not know: the proxy sends the target's.
        Some(dev) => {
            let target = sites::normalize_target(&dev.port.to_string()).unwrap_or_default();
            (site(dir.to_path_buf(), "", Some(Proxy { target, rewrite_host: true })), Some(dev.command))
        }
        None => (site(framework::docroot(dir), if web == Web::Frankenphp { "" } else { php }, None), None),
    }
}

/// `.env` keys that point a Laravel app at a new MySQL or PostgreSQL database and its own user.
pub fn db_env(pg: bool, port: u16, db: &str, user: &str, pw: &str) -> Vec<(&'static str, String)> {
    vec![
        ("DB_CONNECTION", String::from(if pg { "pgsql" } else { "mysql" })),
        ("DB_HOST", String::from("127.0.0.1")),
        ("DB_PORT", port.to_string()),
        ("DB_DATABASE", db.to_string()),
        ("DB_USERNAME", user.to_string()),
        ("DB_PASSWORD", pw.to_string()),
    ]
}

/// The New project card: inputs, then the running command's output.
pub struct NewProject {
    pub template: Template,
    pub parent: String,
    pub name: String,
    pub flavor: &'static str,
    pub bun: bool,
    pub url: String,
    /// Laravel: create a database and user named after the project, set in `.env`.
    pub create_db: bool,
    pub error: Option<String>,
    pub task: Option<Task>,
    /// The folder being made (kept on failure for the user to look at).
    pub dir: Option<PathBuf>,
    /// After success: (host, next steps).
    pub done: Option<(String, String)>,
    pick_rx: Option<Receiver<Result<Option<PathBuf>, String>>>,
}

fn parent_file() -> PathBuf {
    super::super::config::config_dir().join("new-project-parent.txt")
}

impl NewProject {
    /// The parent folder used last, else `~/Projects`.
    pub fn new() -> Self {
        let parent = fs::read_to_string(parent_file()).ok().map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
        Self {
            template: Template::Laravel,
            parent: parent.unwrap_or_else(|| super::super::config::home_dir().join("Projects").display().to_string()),
            name: String::new(),
            flavor: VITE_FLAVORS[1],
            bun: false,
            url: String::new(),
            create_db: false,
            error: None,
            task: None,
            dir: None,
            done: None,
            pick_rx: None,
        }
    }

    pub fn running(&self) -> bool {
        self.task.as_ref().is_some_and(|t| t.done.is_none())
    }

    /// Programs the template runs, by their command name.
    pub fn needs(&self) -> &'static [&'static str] {
        match self.template {
            Template::Laravel | Template::Ci4 => &["php", "composer"],
            Template::WordPress => &["curl"],
            Template::Vite if self.bun => &["bun"],
            Template::Vite => &["npm"],
            Template::EmptyPhp => &[],
            Template::Git => &["git"],
        }
    }

    /// The command lines, run one after the other in the parent folder (empty for Empty PHP).
    /// `extract` is the unpack command for a zip into a folder (`platform::extract_argv`).
    pub fn commands(&self, extract: &dyn Fn(&Path, &Path) -> Result<Vec<std::ffi::OsString>, String>) -> Result<Vec<String>, String> {
        let name = self.name.as_str();
        Ok(match self.template {
            Template::Laravel => vec![format!("composer create-project laravel/laravel {name} --no-interaction")],
            Template::Ci4 => vec![format!("composer create-project codeigniter4/appstarter {name} --no-interaction")],
            Template::WordPress => {
                let zip = Path::new(name).join("latest.zip");
                let argv = extract(&zip, Path::new(name))?;
                let unpack: Vec<String> = argv.iter().map(|a| a.to_string_lossy().into_owned()).collect();
                vec![format!("curl -fL --no-progress-meter -A glint -o {} {WORDPRESS_ZIP}", zip.display()), unpack.join(" ")]
            }
            Template::Vite if self.bun => vec![format!("bun create vite {name} --template {} --no-interactive", self.flavor), format!("cd {name} && bun install")],
            Template::Vite => vec![format!("npm create vite@latest {name} -- --template {} --no-interactive", self.flavor), format!("cd {name} && npm install")],
            Template::EmptyPhp => Vec::new(),
            Template::Git => vec![format!("git clone {} {name}", self.url.trim())],
        })
    }
}

/// WordPress unpacks to `<dir>/wordpress/`: its files move up to `<dir>`, the zip goes.
fn flatten_wordpress(dir: &Path) -> Result<(), String> {
    let inner = dir.join("wordpress");
    if inner.is_dir() {
        for entry in fs::read_dir(&inner).map_err(|e| format!("Could not read {}: {e}", inner.display()))?.flatten() {
            let to = dir.join(entry.file_name());
            fs::rename(entry.path(), &to).map_err(|e| format!("Could not move {}: {e}", entry.path().display()))?;
        }
        let _ = fs::remove_dir(&inner);
    }
    let _ = fs::remove_file(dir.join("latest.zip"));
    Ok(())
}

impl EnvState {
    /// The running MySQL, MariaDB or PostgreSQL for the Laravel database option: the default one, else any.
    pub(super) fn project_db_server(&self) -> Option<(Kind, String)> {
        let running: Vec<(Kind, String)> = [Kind::Mysql, Kind::Mariadb, Kind::Postgres]
            .into_iter()
            .filter_map(|kind| {
                let ver = self.active(kind)?;
                self.version_running(kind, &ver).then_some((kind, ver))
            })
            .collect();
        super::pick_db(&self.pref_db, &running)
    }

    /// Checks the inputs and tools, then starts the template's commands on a worker.
    pub(super) fn start_new_project(&mut self) -> Result<(), String> {
        let Some(np) = self.new_project.as_ref() else { return Ok(()) };
        valid_name(&np.name)?;
        if np.template == Template::Git {
            valid_git_url(np.url.trim())?;
        }
        let parent = PathBuf::from(np.parent.trim());
        if np.parent.trim().is_empty() || !parent.is_absolute() {
            return Err(String::from("Choose the parent folder (a full path)"));
        }
        let dir = parent.join(&np.name);
        if dir.exists() {
            return Err(format!("{} already exists", dir.display()));
        }
        let host = super::default_host(&dir.display().to_string());
        if self.sites.iter().any(|s| s.host == host) {
            return Err(format!("{host} already has a site"));
        }
        let web = self.default_web();
        let php = self.active(Kind::Php).unwrap_or_default();
        let php_site = !matches!(np.template, Template::Vite | Template::Git);
        if php_site && php.is_empty() && web != Web::Frankenphp {
            return Err(missing("php"));
        }
        let draft = Site { host: String::new(), root: dir.clone(), php, ssl: false, web, proxy: None, worker: false };
        let path = platform::prepend_path(&std::env::var_os("PATH").unwrap_or_default(), &self.site_tool_path(&draft));
        if let Some(tool) = np.needs().iter().find(|t| !on_path(&path, t)) {
            return Err(missing(tool));
        }
        let commands = np.commands(&|file, dest| platform::extract_argv(file, dest, std::env::consts::OS, &|t| platform::which(t).is_some()))?;
        fs::create_dir_all(&parent).map_err(|e| format!("Could not create {}: {e}", parent.display()))?;
        let _ = fs::write(parent_file(), parent.display().to_string());
        if matches!(np.template, Template::WordPress | Template::EmptyPhp) {
            fs::create_dir(&dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
        }
        if np.template == Template::EmptyPhp {
            fs::write(dir.join("index.php"), "<?php\necho 'Hello from ' . basename(__DIR__) . ' on PHP ' . PHP_VERSION;\n").map_err(|e| format!("Could not write index.php: {e}"))?;
        }
        let envs: Vec<(&'static str, std::ffi::OsString)> = self.tool_env().into_iter().map(|(k, v)| (k, v.into_os_string())).collect();
        let title = format!("{} {}", np.template.label(), np.name);
        let task = Task::spawn(title, parent, commands, move |line| {
            let mut cmd = siteprocs::shell(line);
            // npm asks before it downloads create-vite; nothing can answer on a worker.
            cmd.env("PATH", &path).env("npm_config_yes", "true").envs(envs.iter().map(|(k, v)| (*k, v.clone())));
            cmd
        });
        let np = self.new_project.as_mut().expect("checked above");
        np.task = Some(task);
        np.dir = Some(dir);
        np.done = None;
        np.error = None;
        Ok(())
    }

    /// After the commands succeeded: the site (and its dev process), saved the way the site
    /// form saves; Laravel's optional database. Returns the next-steps line.
    pub(super) fn finish_new_project(&mut self) -> Result<(String, String), String> {
        let np = self.new_project.as_ref().ok_or_else(|| String::from("No new project"))?;
        let dir = np.dir.clone().ok_or_else(|| String::from("No project folder"))?;
        let (template, name, create_db) = (np.template, np.name.clone(), np.create_db);
        if template == Template::WordPress {
            flatten_wordpress(&dir)?;
        }
        let host = super::default_host(&dir.display().to_string());
        let php = self.active(Kind::Php).unwrap_or_default();
        let (site, command) = site_for(&dir, &host, &php, self.default_web());
        if let Some(command) = command {
            let def = siteprocs::ProcDef { host: host.clone(), command, with_site: true };
            if !self.site_procs.defs.iter().any(|d| d.key() == def.key()) {
                self.site_procs.defs.push(def);
                self.site_procs_save();
            }
        }
        let laravel = framework::detect(&dir) == Some(framework::Framework::Laravel);
        self.sites.push(site);
        self.commit_sites()?;
        let mut steps = vec![format!("{host} is ready")];
        if laravel && create_db {
            match self.project_db(&dir, &name) {
                Ok(db) => steps.push(format!("database {db} created and set in .env; run `php artisan migrate` in the site's Terminal")),
                Err(e) => steps.push(format!("database not created: {e}")),
            }
        }
        if laravel {
            steps.push(String::from("Mail sends to Mailpit with one click; more databases: Environment > MySQL > Databases"));
        } else if self.sites.last().is_some_and(|s| s.proxy.is_some()) {
            steps.push(String::from("its dev server starts with the stack (Site processes)"));
        }
        Ok((host, steps.join(". ")))
    }

    /// A database and user named after the project on the running MySQL/MariaDB/PostgreSQL,
    /// written to `.env`.
    fn project_db(&mut self, dir: &Path, name: &str) -> Result<String, String> {
        let (kind, ver) = self.project_db_server().ok_or_else(|| String::from("no database server is running"))?;
        // glint's servers start with an empty root password until the user sets one.
        self.dbtools.pws.entry(svc_key(kind, &ver)).or_default();
        let conn = self.db_conn(kind, &ver).ok_or_else(|| String::from("unlock the server on its Databases card first"))?;
        let db: String = name.replace(['-', '.'], "_");
        let user: String = db.chars().take(32).collect();
        dbtools::valid_db(&db)?;
        dbtools::valid_user(&user)?;
        let pw = dbtools::new_password();
        conn.sql(None, &conn.create_sql(&db, Some((&user, &pw))))?;
        let file = dir.join(".env");
        let text = fs::read_to_string(&file).map_err(|e| format!("Could not read {}: {e}", file.display()))?;
        let pairs = db_env(conn.pg, conn.port, &db, &user, &pw);
        let pairs: Vec<(&str, &str)> = pairs.iter().map(|(k, v)| (*k, v.as_str())).collect();
        fs::write(&file, dotenv::set(&text, &pairs)).map_err(|e| format!("Could not write {}: {e}", file.display()))?;
        Ok(db)
    }

    /// The New project card under the site list.
    pub(super) fn new_project_ui(&mut self, ui: &mut Ui, p: &Palette) {
        let db_server = self.project_db_server().map(|(kind, _)| kind.label());
        let db_running = db_server.is_some();
        let Some(np) = self.new_project.as_mut() else { return };
        if let Some(rx) = &np.pick_rx {
            match rx.try_recv() {
                Ok(picked) => {
                    np.pick_rx = None;
                    match picked {
                        Ok(Some(dir)) => np.parent = dir.display().to_string(),
                        Ok(None) => {}
                        Err(e) => np.error = Some(e),
                    }
                }
                Err(TryRecvError::Disconnected) => np.pick_rx = None,
                Err(TryRecvError::Empty) => ui.ctx().request_repaint_after(Duration::from_millis(250)),
            }
        }
        let mut finished = false;
        if let Some(task) = np.task.as_mut() {
            let was = task.done.is_none();
            if task.poll() {
                ui.ctx().request_repaint_after(Duration::from_millis(250));
            }
            finished = was && task.done == Some(true);
        }
        let running = np.running();
        let preview = np.commands(&|file, dest| platform::extract_argv(file, dest, std::env::consts::OS, &|t| platform::which(t).is_some())).map(|c| c.join(" && ")).unwrap_or_else(|e| e);
        let (mut create, mut close, mut cancel, mut browse, mut mail) = (false, false, false, false, None);
        ui.add_space(12.0);
        card(ui, p, |ui| {
            ui.set_width(ui.available_width());
            card_title(ui, "New project", "A project folder from a template, added as a site", p);
            ui.add_space(10.0);
            ui.add_enabled_ui(!running, |ui| {
                egui::Grid::new("new-project").num_columns(2).spacing([18.0, 10.0]).show(ui, |ui| {
                    ui.label(RichText::new("Template").color(p.muted).size(11.0));
                    egui::ComboBox::from_id_salt("new-project-template").selected_text(np.template.label()).show_ui(ui, |ui| {
                        for t in Template::ALL {
                            ui.selectable_value(&mut np.template, t, t.label());
                        }
                    });
                    ui.end_row();
                    if np.template == Template::Vite {
                        ui.label(RichText::new("Flavor").color(p.muted).size(11.0));
                        ui.horizontal(|ui| {
                            for f in VITE_FLAVORS {
                                ui.radio_value(&mut np.flavor, f, f);
                            }
                            ui.add_space(12.0);
                            ui.radio_value(&mut np.bun, false, "npm");
                            ui.radio_value(&mut np.bun, true, "Bun");
                        });
                        ui.end_row();
                    }
                    if np.template == Template::Git {
                        ui.label(RichText::new("Repository").color(p.muted).size(11.0));
                        ui.add(egui::TextEdit::singleline(&mut np.url).margin(egui::Margin::symmetric(8, 5)).hint_text("https://github.com/user/repo.git").desired_width(320.0));
                        ui.end_row();
                    }
                    ui.label(RichText::new("Parent folder").color(p.muted).size(11.0));
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut np.parent).margin(egui::Margin::symmetric(8, 5)).desired_width(320.0));
                        if ghost_button(ui, "Browse", Icon::Folder, p).clicked() {
                            browse = true;
                        }
                    });
                    ui.end_row();
                    ui.label(RichText::new("Name").color(p.muted).size(11.0));
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut np.name).margin(egui::Margin::symmetric(8, 5)).hint_text("my-app").desired_width(200.0));
                        let host = if np.name.is_empty() { String::new() } else { super::default_host(&np.name) };
                        if !host.is_empty() {
                            ui.label(RichText::new(format!("→ {host}")).color(p.faint).size(11.0));
                        }
                    });
                    ui.end_row();
                    if np.template == Template::Laravel {
                        ui.label(RichText::new("Database").color(p.muted).size(11.0));
                        let mut on = np.create_db && db_running;
                        if ui
                            .add_enabled(db_running, egui::Checkbox::new(&mut on, format!("Create a {} database and user named after it, set in .env", db_server.unwrap_or("MySQL"))))
                            .on_disabled_hover_text("Start MySQL, MariaDB or PostgreSQL on the Environment page first")
                            .changed()
                        {
                            np.create_db = on;
                        }
                        ui.end_row();
                    }
                });
            });
            ui.add_space(6.0);
            ui.label(RichText::new(if preview.is_empty() { String::from("Writes index.php") } else { preview }).font(egui::FontId::monospace(10.5)).color(p.faint));
            if let Some(error) = &np.error {
                ui.add_space(6.0);
                ui.label(RichText::new(error).color(p.danger).size(11.0));
            }
            if let Some((host, steps)) = &np.done {
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(format!("Next steps: {steps}.")).color(p.success).size(11.0));
                    if steps.contains("Mailpit") && ghost_button(ui, "Mail", Icon::Send, p).clicked() {
                        mail = Some(host.clone());
                    }
                });
            }
            if let Some(task) = &np.task {
                ui.add_space(6.0);
                let status = match task.done {
                    None => "running…",
                    Some(true) => "done",
                    Some(false) => "failed",
                };
                ui.label(RichText::new(format!("{}: {status}", task.title)).color(if task.done == Some(false) { p.danger } else { p.muted }).size(11.0));
                if task.done == Some(false) {
                    if let Some(dir) = &np.dir {
                        ui.label(RichText::new(format!("{} is left as it is for you to inspect.", dir.display())).color(p.faint).size(10.5));
                    }
                }
                egui::ScrollArea::vertical().max_height(220.0).stick_to_bottom(true).id_salt("new-project-log").show(ui, |ui| {
                    let mut text = task.lines.join("\n");
                    ui.add(egui::TextEdit::multiline(&mut text).font(egui::FontId::monospace(11.0)).desired_width(f32::INFINITY).interactive(false));
                });
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if running {
                    if ghost_button(ui, "Cancel", Icon::Close, p).clicked() {
                        cancel = true;
                    }
                } else {
                    if action_button(ui, "Create", Icon::Plus, true, p, np.done.is_none()).clicked() {
                        create = true;
                    }
                    if ghost_button(ui, "Close", Icon::Close, p).clicked() {
                        close = true;
                    }
                }
            });
        });
        if browse && np.pick_rx.is_none() {
            let start = np.parent.trim().to_string();
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(platform::pick_folder(&start));
            });
            np.pick_rx = Some(rx);
        }
        if cancel {
            if let Some(task) = &np.task {
                task.cancel();
            }
        }
        if close {
            self.new_project = None;
            return;
        }
        if let Some(host) = mail {
            self.site_tool_act(sitetools::ToolAction::Toggle(host, sitetools::Tool::Mail));
        }
        let result = if create {
            self.start_new_project().map(|()| None)
        } else if finished {
            self.finish_new_project().map(Some)
        } else {
            Ok(None)
        };
        if let Some(np) = self.new_project.as_mut() {
            match result {
                Ok(Some(done)) => np.done = Some(done),
                Ok(None) => {}
                Err(e) => np.error = Some(e),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    fn form(template: Template, name: &str) -> NewProject {
        NewProject { template, name: name.to_string(), ..NewProject::new() }
    }

    fn tar(file: &Path, dest: &Path) -> Result<Vec<OsString>, String> {
        platform::extract_argv(file, dest, "windows", &|_| false)
    }

    #[test]
    fn names() {
        for ok in ["blog", "my-app", "shop_2", "a", "api.v2"] {
            assert!(valid_name(ok).is_ok(), "{ok}");
        }
        for bad in ["", "My App", "-x", ".x", "x.", "a&b", "a b", "x/y", "x\\y", "%PATH%", "con", "nul.txt", "com1", "lpt9", &"a".repeat(65)] {
            assert!(valid_name(bad).is_err(), "{bad}");
        }
        assert!(valid_name("console").is_ok());
        assert!(valid_git_url("https://github.com/laravel/laravel.git").is_ok());
        assert!(valid_git_url("git@github.com:user/repo.git").is_ok());
        for bad in ["", "--upload-pack=x", "https://x/y && del", "https://x/$(id)", "a\"b", "https://x/%TEMP%"] {
            assert!(valid_git_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn command_lines() {
        let cmd = |np: &NewProject| np.commands(&tar).unwrap();
        assert_eq!(cmd(&form(Template::Laravel, "blog")), ["composer create-project laravel/laravel blog --no-interaction"]);
        assert_eq!(cmd(&form(Template::Ci4, "shop")), ["composer create-project codeigniter4/appstarter shop --no-interaction"]);
        let zip = Path::new("wp").join("latest.zip").display().to_string();
        assert_eq!(cmd(&form(Template::WordPress, "wp")), [format!("curl -fL --no-progress-meter -A glint -o {zip} https://wordpress.org/latest.zip"), format!("tar -xf {zip} -C wp")]);
        let mut vite = form(Template::Vite, "ui");
        vite.flavor = "vue";
        assert_eq!(cmd(&vite), ["npm create vite@latest ui -- --template vue --no-interactive", "cd ui && npm install"]);
        assert_eq!(vite.needs(), ["npm"]);
        vite.bun = true;
        assert_eq!(cmd(&vite), ["bun create vite ui --template vue --no-interactive", "cd ui && bun install"]);
        assert_eq!(vite.needs(), ["bun"]);
        assert!(cmd(&form(Template::EmptyPhp, "hello")).is_empty());
        let mut git = form(Template::Git, "repo");
        git.url = String::from(" https://github.com/user/repo.git ");
        assert_eq!(cmd(&git), ["git clone https://github.com/user/repo.git repo"]);
        assert_eq!(git.needs(), ["git"]);
        assert_eq!(form(Template::Laravel, "x").needs(), ["php", "composer"]);
        // Linux without unzip/bsdtar/python3: the error names what to install.
        let none = |f: &Path, d: &Path| platform::extract_argv(f, d, "linux", &|_| false);
        assert!(form(Template::WordPress, "wp").commands(&none).unwrap_err().contains("unzip"));
    }

    #[test]
    fn tool_lookup() {
        let dir = std::env::temp_dir().join(format!("glint-newproj-path-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(if cfg!(windows) { "composer.bat" } else { "composer" }), "").unwrap();
        let path = std::env::join_paths([dir.clone()]).unwrap();
        assert!(on_path(&path, "composer"));
        assert!(!on_path(&path, "git"));
        assert!(missing("composer").contains("Environment page"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn site_records() {
        let base = std::env::temp_dir().join(format!("glint-newproj-sites-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let make = |name: &str, files: &[(&str, &str)]| {
            let dir = base.join(name);
            for (file, text) in files {
                let path = dir.join(file);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, text).unwrap();
            }
            dir
        };
        let laravel = make("blog", &[("artisan", ""), ("public/index.php", ""), ("package.json", r#"{"devDependencies":{"vite":"^7"}}"#)]);
        let (site, proc_cmd) = site_for(&laravel, "blog.test", "8.4.1", Web::Apache);
        assert_eq!(site, Site { host: String::from("blog.test"), root: laravel.join("public"), php: String::from("8.4.1"), ssl: false, web: Web::Apache, proxy: None, worker: false });
        assert_eq!(proc_cmd, None);
        // FrankenPHP runs its own PHP.
        assert_eq!(site_for(&laravel, "blog.test", "8.4.1", Web::Frankenphp).0.php, "");
        let vite = make("ui", &[("package.json", r#"{"scripts":{"dev":"vite"},"devDependencies":{"vite":"^7"}}"#), ("index.html", "")]);
        let (site, proc_cmd) = site_for(&vite, "ui.test", "8.4.1", Web::Nginx);
        assert_eq!(site.proxy, Some(Proxy { target: String::from("http://localhost:5173"), rewrite_host: true }));
        assert_eq!((site.root.as_path(), site.php.as_str(), proc_cmd.as_deref()), (vite.as_path(), "", Some("npm run dev")));
        let bun = make("bunui", &[("package.json", r#"{"devDependencies":{"vite":"^7"}}"#), ("bun.lock", "")]);
        assert_eq!(site_for(&bun, "bunui.test", "", Web::Apache).1.as_deref(), Some("bun run dev"));
        let wp = make("wp", &[("wordpress/wp-load.php", ""), ("wordpress/wp-admin/index.php", ""), ("latest.zip", "")]);
        flatten_wordpress(&wp).unwrap();
        assert!(wp.join("wp-load.php").is_file() && wp.join("wp-admin").is_dir() && !wp.join("wordpress").exists() && !wp.join("latest.zip").exists());
        let (site, _) = site_for(&wp, "wp.test", "8.3.0", Web::Apache);
        assert_eq!((site.root, site.proxy), (wp.clone(), None));
        let hello = make("hello", &[("index.php", "<?php")]);
        assert_eq!(site_for(&hello, "hello.test", "8.3.0", Web::Apache).0.root, hello);
        let pairs = db_env(false, 13406, "blog", "blog", "pw");
        assert_eq!(dotenv::set("DB_CONNECTION=sqlite\n# DB_DATABASE=laravel\n", &pairs.iter().map(|(k, v)| (*k, v.as_str())).collect::<Vec<_>>()), "DB_CONNECTION=mysql\n# DB_DATABASE=laravel\nDB_HOST=127.0.0.1\nDB_PORT=13406\nDB_DATABASE=blog\nDB_USERNAME=blog\nDB_PASSWORD=pw\n");
        assert_eq!(db_env(true, 15432, "blog", "blog", "pw")[..2], [("DB_CONNECTION", String::from("pgsql")), ("DB_HOST", String::from("127.0.0.1"))]);
        let _ = fs::remove_dir_all(base);
    }

    /// The card laid out headlessly on the Sites page: Vite inputs, the command preview, a
    /// missing-tool error after Create, no ID clashes.
    #[test]
    #[ignore]
    fn real_new_project_card_lays_out() {
        use super::super::super::theme;
        let (mut env, settings) = super::super::scratch::env("frankenphp", &[], &[]);
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        theme::apply(&ctx, &settings);
        let p = Palette::from_settings(&settings);
        let mut np = NewProject { template: Template::Vite, name: String::from("card-app"), parent: std::env::temp_dir().join("glint-newproj").display().to_string(), ..NewProject::new() };
        np.bun = true;
        env.new_project = Some(np);
        let frame = |env: &mut EnvState| {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| env.show_sites(ui, &p));
            });
            out.textures_delta.clear();
            out.shapes.iter().filter_map(|s| if let egui::Shape::Text(t) = &s.shape { Some(t.galley.text().to_string()) } else { None }).collect::<Vec<_>>().join("\n")
        };
        let text = frame(&mut env);
        for needle in ["New project", "Template", "Flavor", "Parent folder", "→ card-app.test", "bun create vite card-app --template react --no-interactive && cd card-app && bun install", "Create"] {
            assert!(text.contains(needle), "lacks {needle}: {text}");
        }
        assert!(!text.contains("ID clash") && !text.contains("Double use"), "{text}");
        // Git without git on PATH, or an invalid URL: the card shows why, nothing runs.
        env.new_project.as_mut().unwrap().template = Template::Git;
        env.new_project.as_mut().unwrap().url = String::from("https://x/$(id)");
        let err = env.start_new_project().unwrap_err();
        env.new_project.as_mut().unwrap().error = Some(err.clone());
        let text = frame(&mut env);
        assert!(text.contains("Enter a Git URL") && env.new_project.as_ref().unwrap().task.is_none(), "{text}");
        println!("card ok; error shown: {err}");
    }

    /// Runs the card's flow until the task ends; prints the output tail.
    fn run(env: &mut EnvState, secs: u64) {
        let deadline = std::time::Instant::now() + Duration::from_secs(secs);
        while env.new_project.as_mut().unwrap().task.as_mut().unwrap().poll() {
            assert!(std::time::Instant::now() < deadline, "timeout");
            std::thread::sleep(Duration::from_millis(200));
        }
        let task = env.new_project.as_ref().unwrap().task.as_ref().unwrap();
        let tail = task.lines.iter().rev().take(10).rev().cloned().collect::<Vec<_>>().join("\n");
        println!("--- {}: {:?}\n{tail}", task.title, task.done);
        assert_eq!(task.done, Some(true), "{tail}");
    }

    /// Real Vite (npm) and Laravel projects made in `%TEMP%\glint-newproj` with the scratch
    /// FrankenPHP root's tools, registered through the real save path (sites.tsv of the scratch
    /// config; the hosts file is left alone because the new host counts as applied), and the
    /// Laravel site served by FrankenPHP.
    #[test]
    #[ignore]
    fn real_new_projects() {
        use super::super::scratch;
        let http = 18897;
        let (mut env, _) = scratch::env("frankenphp", &[("frankenphp_http", http), ("frankenphp_https", 18898)], &[Kind::Frankenphp, Kind::Composer, Kind::Mkcert]);
        env.write_shims().unwrap();
        let parent = std::env::temp_dir().join("glint-newproj");
        let mut made = Vec::new();
        for (template, name) in [(Template::Vite, "np-vite"), (Template::Laravel, "np-laravel")] {
            let dir = parent.join(name);
            let _ = fs::remove_dir_all(&dir);
            env.sites.clear();
            // The hosts file already "has" the new host: commit_sites never elevates here.
            env.applied_hosts = vec![super::super::default_host(&dir.display().to_string())];
            env.new_project = Some(NewProject { template, name: name.to_string(), parent: parent.display().to_string(), ..NewProject::new() });
            env.start_new_project().unwrap();
            run(&mut env, 1200);
            let (host, steps) = env.finish_new_project().unwrap();
            println!("{host}: {steps}");
            let (saved, error) = sites::load(&env.sites_path());
            assert!(error.is_none(), "{error:?}");
            println!("sites.tsv: {saved:?}");
            made.push((saved.into_iter().next().unwrap(), dir));
        }
        let (vite, vite_dir) = &made[0];
        assert_eq!(vite.host, "np-vite.test");
        assert_eq!(vite.proxy, Some(Proxy { target: String::from("http://localhost:5173"), rewrite_host: true }));
        assert!(vite_dir.join("node_modules").join("vite").is_dir());
        let procs = env.site_procs.defs.iter().find(|d| d.host == "np-vite.test").expect("dev process");
        assert_eq!((procs.command.as_str(), procs.with_site), ("npm run dev", true));
        let (laravel, laravel_dir) = &made[1];
        assert_eq!((laravel.host.as_str(), laravel.web, laravel.proxy.is_none()), ("np-laravel.test", Web::Frankenphp, true));
        assert_eq!(laravel.root, laravel_dir.join("public"));
        env.sites = vec![laravel.clone()];
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            env.start_web().unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(60);
            while !super::super::super::services::port_open(http) {
                assert!(std::time::Instant::now() < deadline, "port");
                std::thread::sleep(Duration::from_millis(200));
            }
            scratch::status("np-laravel.test", http, "/")
        }));
        env.stop_stack();
        // sites.tsv, site_procs.tsv and the remembered parent: the scratch root had none before.
        let config = super::super::super::config::config_dir();
        assert!(config.starts_with(scratch::root("frankenphp")), "{}", config.display());
        let _ = fs::remove_dir_all(config);
        let code = result.unwrap();
        println!("GET http://np-laravel.test:{http}/ -> {code}");
        assert_eq!(code, "200");
    }
}
