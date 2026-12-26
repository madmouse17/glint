mod apache;
mod blockers;
mod catalog;
pub mod cli;
mod dbtools;
mod detail;
mod doctor;
mod dotenv;
mod engines;
mod envpage;
mod fetch;
mod framework;
mod frankenphp;
pub(crate) mod hosts;
pub mod import;
#[cfg(test)]
mod links;
mod logview;
mod mail;
mod mcp;
pub mod mysql;
mod newproj;
mod nginx;
mod octane;
mod osprobe;
mod paths;
mod phpini;
pub(crate) mod platform;
mod procs;
mod project;
mod rust;
#[cfg(test)]
mod scratch;
mod shims;
mod siteprocs;
mod sites;
mod sitetools;
pub mod ssl;
mod svc;
mod wizard;
mod xdebug;

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use eframe::egui::{self, RichText, Ui};

pub use doctor::{ask_to_show, Instance};
pub use paths::{EnvPaths, Kind};

use super::config::Settings;
use super::icons::Icon;
use super::theme::{Glass, Palette};
use super::{action_button, badge, card, card_title, empty_hint, ghost_button, open_path};
use catalog::{merged, Release};
use engines::{Index, Run, ENGINES};
use fetch::JobMsg;
use sites::Web;
use svc::svc_key;

/// Auto picks Apache unless only another server is installed; a chosen one wins when installed.
fn pick_web(chosen: &str, installed: impl Fn(Kind) -> bool) -> Web {
    let have: Vec<Web> = Web::ALL.into_iter().filter(|w| installed(w.kind())).collect();
    have.iter().copied().find(|w| w.slug() == chosen).or_else(|| have.first().copied()).unwrap_or_default()
}

/// Database servers a new project may use: the chosen running one, else (Auto) the first running.
fn pick_db(chosen: &str, running: &[(Kind, String)]) -> Option<(Kind, String)> {
    running.iter().find(|(k, _)| k.slug() == chosen).or(running.first()).cloned()
}

/// What a new default means for this engine: shims change at once, running services may not.
fn default_note(kind: Kind) -> &'static str {
    match engines::get(kind).run {
        Run::None => "open a new terminal to use it",
        Run::PhpPool => "saved sites keep their own PHP; new sites get the default",
        Run::Sql(_) => "a running server keeps its version until you stop it",
        Run::Apache | Run::Nginx | Run::Frankenphp | Run::Simple(_) => "a running server restarts on the new version",
    }
}

/// The default of a port setting, by its engine-table key.
pub fn port_default(key: &str) -> u16 {
    engines::port_default(key)
}

struct Job {
    kind: Kind,
    version: String,
    rx: Receiver<JobMsg>,
    progress: String,
    cancel: fetch::Cancel,
}

/// Downloads at least this large ask before they start.
const BIG_DOWNLOAD: u64 = 300 * 1024 * 1024;

/// The cached version list of one kind and the fetch that refreshes it.
#[derive(Default)]
struct IndexState {
    /// When the list was last read from the source (seconds since the epoch); 0 = never.
    at: u64,
    rx: Option<Receiver<Result<Vec<Release>, String>>>,
    error: Option<String>,
}

/// The "Install version" panel of one engine.
struct Picker {
    kind: Kind,
    filter: String,
    typed: String,
}

/// A local archive whose kind or version could not be read from the file name.
struct FileForm {
    path: PathBuf,
    kind: Kind,
    version: String,
    error: Option<String>,
}

#[derive(Clone)]
struct Form {
    index: Option<usize>,
    host: String,
    root: String,
    php: String,
    ssl: bool,
    web: Web,
    error: Option<String>,
    fw: framework::RootPick,
    proxy: ProxyForm,
    /// FrankenPHP worker mode.
    worker: bool,
    /// Octane state and composer.json `ext-*` of the folder, re-read when the folder changes.
    probe: Option<(String, octane::State, Vec<String>)>,
}

/// The proxy half of the site form: target, Host handling, and the dev command to run.
#[derive(Clone, Default)]
struct ProxyForm {
    on: bool,
    target: String,
    rewrite_host: bool,
    command: String,
    run: bool,
    /// The folder the detection below belongs to.
    folder: String,
    dev: Option<framework::DevServer>,
}

impl ProxyForm {
    /// Re-detects the dev server when the folder changed; fills the target and command the
    /// user left empty or as the last detection put them. A new site whose folder holds a JS
    /// app and no PHP framework turns into a proxy site.
    fn sync(&mut self, folder: &str, fw: Option<framework::Framework>, new_site: bool) {
        let folder = folder.trim();
        if folder == self.folder {
            return;
        }
        self.folder = folder.to_string();
        let old = self.dev.take();
        self.dev = if folder.is_empty() { None } else { framework::dev_server(std::path::Path::new(folder)) };
        let old_target = old.as_ref().map(|d| d.port.to_string()).unwrap_or_default();
        let old_command = old.as_ref().map(|d| d.command.clone()).unwrap_or_default();
        if let Some(dev) = &self.dev {
            if self.target.trim().is_empty() || self.target == old_target {
                self.target = dev.port.to_string();
            }
            if self.command.trim().is_empty() || self.command == old_command {
                self.command = dev.command.clone();
            }
        }
        if new_site {
            self.on = self.dev.is_some() && matches!(fw, None | Some(framework::Framework::Static));
        }
    }

    fn from_site(site: &sites::Site, command: Option<String>) -> Self {
        let mut out = Self { on: site.proxy.is_some(), ..Self::default() };
        if let Some(proxy) = &site.proxy {
            out.target = proxy.target.clone();
            out.rewrite_host = proxy.rewrite_host;
        }
        out.folder = site.root.display().to_string();
        out.dev = framework::dev_server(&site.root);
        // The command it already runs, else the detected one; "Add" stays unticked on edit.
        out.command = command.or_else(|| out.dev.as_ref().map(|d| d.command.clone())).unwrap_or_default();
        out
    }
}

enum SiteAction {
    Add,
    Edit(usize),
    Delete(usize),
    AskDelete(String),
    CancelDelete,
    Open(usize),
    Terminal(usize),
    Export(usize),
}

enum FormAction {
    Save,
    Cancel,
    Browse,
    Octane(OctaneAction),
}

pub struct EnvState {
    pub paths: EnvPaths,
    /// Pinned releases plus every cached or freshly read version list.
    releases: Vec<Release>,
    index: BTreeMap<Kind, IndexState>,
    installed: BTreeMap<Kind, Vec<String>>,
    job: Option<Job>,
    confirm: Option<(Kind, String)>,
    restart: Vec<String>,
    last_error: Option<String>,
    notice: Option<String>,
    /// Every port of the engine table, by settings key.
    ports: BTreeMap<&'static str, u16>,
    /// "Joins the stack", by engine slug.
    uses: BTreeMap<&'static str, bool>,
    sup: procs::Supervisor,
    sites: Vec<sites::Site>,
    sites_error: Option<String>,
    form: Option<Form>,
    conflicts: Vec<String>,
    applied_hosts: Vec<String>,
    autostart: bool,
    active: BTreeMap<String, String>,
    /// Web server of new sites and database server of new projects (kind slugs; empty = Auto).
    pref_web: String,
    pref_db: String,
    sql_job: Option<svc::SqlJob>,
    /// A templated service whose one-time init (PostgreSQL `initdb`) runs on a worker.
    init_job: Option<(Kind, String, Receiver<Result<(), String>>)>,
    sql_pw: String,
    setup_open: Option<(Kind, String)>,
    ca_trusted: Option<bool>,
    ca_rx: Option<Receiver<Result<bool, String>>>,
    /// One draft per `engines::ports()` entry, in that order.
    port_draft: Vec<u16>,
    ports_restart: bool,
    /// The site whose Delete waits for "Delete site" or "Cancel".
    confirm_site: Option<String>,
    pick_rx: Option<Receiver<Result<Option<PathBuf>, String>>>,
    file_form: Option<FileForm>,
    on_path: Option<bool>,
    path_rx: Option<Receiver<Result<bool, String>>>,
    folder_rx: Option<Receiver<Result<Option<PathBuf>, String>>>,
    wizard: Option<wizard::Wizard>,
    detail: Option<detail::Detail>,
    picker: Option<Picker>,
    catalog_filter: String,
    /// Section the Environment page scrolls to on its next frame.
    jump: Option<&'static str>,
    /// A chosen release whose download size is being read.
    size_rx: Option<(Release, Receiver<Option<u64>>)>,
    /// A large release waiting for "Download" or "Cancel": (release, bytes).
    big: Option<(Release, u64)>,
    env_rx: Option<Receiver<Result<usize, String>>>,
    /// Wave A: the data-root lock, the Doctor page.
    instance: doctor::Instance,
    doctor: doctor::Doctor,
    dbtools: dbtools::DbTools,
    site_procs: siteprocs::SiteProcs,
    logs_view: logview::LogView,
    /// The Mail page: Mailpit's inbox.
    mail_view: mail::MailView,
    /// Proxy targets that refuse connections ("upstream down" in the site list).
    upstreams: sites::UpstreamProbe,
    /// Octane install commands of the site form, with their output.
    octane_task: Option<octane::Task>,
    /// The Mail or Share panel open under a site row.
    site_tool: Option<sitetools::Open>,
    /// Quick tunnels of shared sites; dropping one stops its cloudflared.
    tunnels: Vec<sitetools::Tunnel>,
    /// The New project card on the Sites page.
    new_project: Option<newproj::NewProject>,
    /// Last `cli::sync_external` run, and the config.conf / sites.tsv mtimes it saw.
    ext_at: std::time::Instant,
    ext_stamp: cli::Stamps,
    /// Programs outside glint holding its ports, and a running "Stop <stack>".
    blockers: blockers::Blockers,
    /// Errors and results the app shows as its toast.
    toasts: Toasts,
}

/// The app toast's feed: a new `last_error` once, and never the same text twice in a row.
#[derive(Default)]
struct Toasts {
    seen_error: Option<String>,
    last: Option<String>,
    pending: Option<String>,
}

impl Toasts {
    fn push(&mut self, text: String) {
        if self.last.as_ref() != Some(&text) {
            self.last = Some(text.clone());
            self.pending = Some(text);
        }
    }

    fn watch(&mut self, error: Option<&str>) {
        if self.seen_error.as_deref() != error {
            self.seen_error = error.map(String::from);
            if let Some(e) = error {
                self.push(e.to_string());
            }
        }
    }
}

impl EnvState {
    /// Reads what is on disk. No downloads and no network: version lists come from the cache
    /// and are refreshed only when a picker opens.
    pub fn load(settings: &Settings) -> Self {
        Self::load_as(settings, true)
    }

    /// `gui: false` is `glint env`: it never takes the lock and adopts every pid file (even
    /// beside a window), and starts, writes and checks nothing in the background.
    fn load_as(settings: &Settings, gui: bool) -> Self {
        let paths = EnvPaths::new(&settings.env_root);
        let mut installed = BTreeMap::new();
        for kind in Kind::ALL {
            installed.insert(kind, fetch::installed(&paths, kind));
        }
        let mut index = BTreeMap::new();
        let mut cached = Vec::new();
        for kind in Kind::ALL {
            if let Some((at, list)) = catalog::load_cache(&paths.cache(kind), kind) {
                cached.extend(list);
                index.insert(kind, IndexState { at, rx: None, error: None });
            }
        }
        let sites_path = super::config::config_dir().join("sites.tsv");
        let (sites, sites_error) = sites::load(&sites_path);
        let system_hosts = hosts::system_content().unwrap_or_default();
        let listed: Vec<String> = sites.iter().map(|s| s.host.clone()).collect();
        let conflicts = hosts::foreign_conflicts(&system_hosts, &listed);
        let applied_hosts = hosts::managed_hosts(&system_hosts);
        let mut sup = procs::Supervisor::new(paths.logs());
        // A second glint on the same root leaves the first one's services and import copies alone.
        let instance = if gui { doctor::Instance::acquire(&paths.root) } else { doctor::Instance::observe(&paths.root) };
        if !gui {
            sup.adopt(&paths.logs());
        } else if instance.other.is_none() {
            sup.adopt(&paths.logs());
            // Datadir copies an interrupted import left behind.
            import::db::clean_scratch(&paths.root.join("tmp"));
        }
        let autostart = settings.env_autostart;
        let ports: BTreeMap<&'static str, u16> = engines::ports().map(|(_, p)| (p.key, settings.port(p.key))).collect();
        let port_draft = engines::ports().map(|(_, p)| settings.port(p.key)).collect();
        let mut state = Self {
            paths,
            releases: merged(catalog::builtin(), cached),
            index,
            installed,
            job: None,
            confirm: None,
            restart: Vec::new(),
            last_error: None,
            notice: None,
            ports,
            uses: ENGINES.iter().filter_map(|e| e.toggle()).map(|slug| (slug, settings.uses(slug))).collect(),
            sup,
            sites,
            sites_error,
            form: None,
            conflicts,
            applied_hosts,
            autostart,
            active: settings.env_active.clone(),
            pref_web: settings.env_default_web.clone(),
            pref_db: settings.env_default_db.clone(),
            sql_job: None,
            init_job: None,
            sql_pw: String::new(),
            setup_open: None,
            ca_trusted: None,
            ca_rx: None,
            port_draft,
            ports_restart: false,
            confirm_site: None,
            pick_rx: None,
            file_form: None,
            on_path: None,
            path_rx: None,
            folder_rx: None,
            wizard: None,
            detail: None,
            picker: None,
            catalog_filter: String::new(),
            jump: None,
            size_rx: None,
            big: None,
            env_rx: None,
            instance,
            doctor: doctor::Doctor::default(),
            dbtools: dbtools::DbTools::default(),
            site_procs: siteprocs::SiteProcs::load(),
            logs_view: logview::LogView::new(),
            mail_view: mail::MailView::new(),
            upstreams: sites::UpstreamProbe::default(),
            octane_task: None,
            site_tool: None,
            tunnels: Vec::new(),
            new_project: None,
            ext_at: std::time::Instant::now(),
            ext_stamp: cli::stamps(),
            blockers: blockers::Blockers::default(),
            toasts: Toasts::default(),
        };
        if !gui {
            return state;
        }
        state.recheck_ports(Duration::ZERO);
        state.check_ca();
        state.path_job(None);
        if let Err(e) = state.write_shims() {
            state.last_error = Some(e);
        }
        if autostart && state.instance.other.is_none() {
            if let Err(e) = state.start_stack() {
                state.last_error = Some(e);
            }
        }
        state
    }

    /// Newest installed version unless config.conf names another installed one.
    pub fn active(&self, kind: Kind) -> Option<String> {
        let list = self.installed.get(&kind)?;
        // Rust: rustup's default is the truth (`rustup default` may run by hand); it is listed last.
        self.active
            .get(kind.slug())
            .filter(|_| kind != Kind::Rust)
            .filter(|v| list.contains(v))
            .cloned()
            .or_else(|| list.last().cloned())
    }

    fn set_active(&mut self, kind: Kind, ver: String, settings: &mut Settings) -> Result<(), String> {
        if kind == Kind::Rust {
            rust::set_default(&self.paths, &ver)?;
            self.installed.insert(kind, fetch::installed(&self.paths, kind));
        }
        // One process per kind: the running version stops before another becomes active.
        let single = matches!(engines::get(kind).run, Run::Apache | Run::Nginx | Run::Frankenphp | Run::Simple(_));
        let old = self.active(kind).unwrap_or_default();
        let running = single && self.version_running(kind, &old);
        if running {
            self.stop_engine(kind, &old);
        }
        self.active.insert(kind.slug().to_string(), ver.clone());
        settings.env_active = self.active.clone();
        settings.save()?;
        self.write_shims()?;
        if running {
            self.start_engine(kind, &ver)?;
        }
        Ok(())
    }

    /// The main executable (or `composer.phar`) of the active version of `kind`.
    pub fn active_exe(&self, kind: Kind) -> Option<PathBuf> {
        let dir = self.paths.app_dir(kind, &self.active(kind)?);
        let exe = engines::resolve(&dir, engines::get(kind).exe);
        exe.is_file().then_some(exe)
    }

    /// The glint DBX launched by the Database page.
    pub fn dbx_exe(&self) -> Option<PathBuf> {
        self.active_exe(Kind::Dbx)
    }

    /// (HTTP, HTTPS) ports of a web server.
    fn web_ports(&self, web: Web) -> (u16, u16) {
        let (http, https) = web.port_keys();
        (self.port(http), self.port(https))
    }

    /// `host:port` of a site on the web server that serves it.
    /// `host`, or `host:port` when the web server is not on port 80.
    fn site_http(&self, site: &sites::Site) -> String {
        match self.web_ports(site.web).0 {
            80 => site.host.clone(),
            port => format!("{}:{port}", site.host),
        }
    }

    /// The URL a site opens at: https when it has a cert; 80 and 443 are left out.
    fn site_url(&self, site: &sites::Site) -> String {
        let https = self.web_ports(site.web).1;
        if site.ssl && self.cert_for(&site.host).is_some() {
            match https {
                443 => format!("https://{}", site.host),
                port => format!("https://{}:{port}", site.host),
            }
        } else {
            format!("http://{}", self.site_http(site))
        }
    }

    /// Sites for the API Client page: host, folder, and base URL (https when the site has a cert).
    pub fn hurl_sites(&self) -> Vec<(String, PathBuf, String)> {
        self.sites
            .iter()
            .map(|s| (s.host.clone(), s.root.clone(), self.site_url(s)))
            .collect()
    }

    /// Installed versions across all engines (Dashboard).
    pub fn installed_count(&self) -> usize {
        self.installed.values().map(Vec::len).sum()
    }

    /// Opens the import wizard on the Environment page.
    pub fn open_import(&mut self) {
        self.detail = None;
        if self.wizard.is_none() {
            self.wizard = Some(wizard::Wizard::new());
            // The wizard offers PHP versions to install: it is an install picker.
            self.ensure_index(Kind::Php, false);
        }
    }

    /// Opens the empty "add site" form on the Sites page.
    pub fn begin_add_site(&mut self) {
        self.form = Some(Form {
            index: None,
            host: String::new(),
            root: String::new(),
            php: self
                .active(Kind::Php)
                .or_else(|| self.php_options().first().cloned())
                .unwrap_or_default(),
            ssl: false,
            web: self.default_web(),
            error: None,
            fw: framework::RootPick::default(),
            proxy: ProxyForm { run: true, ..ProxyForm::default() },
            worker: false,
            probe: None,
        });
    }

    /// The web server of a new site: the chosen one when installed, else Auto.
    fn default_web(&self) -> Web {
        pick_web(&self.pref_web, |kind| self.is_installed(kind))
    }

    /// Saves the web server (`web`) or the database server of new sites and projects; "" = Auto.
    fn set_pref(&mut self, web: bool, slug: &str, settings: &mut Settings) -> Result<(), String> {
        let mut next = settings.clone();
        *if web { &mut next.env_default_web } else { &mut next.env_default_db } = slug.to_string();
        next.save()?;
        *settings = next;
        *if web { &mut self.pref_web } else { &mut self.pref_db } = slug.to_string();
        Ok(())
    }

    /// An explicit "Install" click on another page (Database, API Client).
    pub fn request_install(&mut self, kind: Kind) {
        if let Err(e) = self.install_latest(kind) {
            self.last_error = Some(e);
        }
    }

    /// Command for glint's DBX. One data dir for every DBX version, so connections survive upgrades.
    pub fn dbx_command(&self) -> Result<Command, String> {
        let exe = self.dbx_exe().ok_or_else(|| String::from("DBX is not installed"))?;
        let data = self.paths.data(Kind::Dbx);
        fs::create_dir_all(&data).map_err(|e| format!("Could not create {}: {e}", data.display()))?;
        let mut cmd = Command::new(&exe);
        cmd.env("DBX_DATA_DIR", &data)
            .current_dir(exe.parent().unwrap_or(&self.paths.root))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        Ok(cmd)
    }

    /// Starts installing the newest known release of `kind` (pinned or cached; no index fetch).
    pub fn install_latest(&mut self, kind: Kind) -> Result<(), String> {
        let rel = self
            .releases
            .iter()
            .find(|r| r.kind == kind)
            .cloned()
            .ok_or_else(|| format!("No {} release known", kind.label()))?;
        self.start_install(rel)
    }

    fn start_install(&mut self, rel: Release) -> Result<(), String> {
        if self.job.is_some() {
            return Err(String::from("Another install is running"));
        }
        let cancel = fetch::Cancel::default();
        self.job = Some(Job {
            kind: rel.kind,
            version: rel.version.clone(),
            rx: fetch::spawn_install_with(rel, self.paths.clone(), cancel.clone()),
            progress: String::from("starting"),
            cancel,
        });
        Ok(())
    }

    /// An "Install" click in the picker: reads the download size first, so a large one
    /// (Flutter is about 1.9 GB) is confirmed before a byte is fetched.
    fn request_release(&mut self, rel: Release) -> Result<(), String> {
        if self.job.is_some() || self.size_rx.is_some() {
            return Err(String::from("Another install is running"));
        }
        let url = rel.url.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(fetch::remote_size(&url));
        });
        self.big = None;
        self.size_rx = Some((rel, rx));
        Ok(())
    }

    fn poll_size(&mut self) {
        let Some((rel, rx)) = self.size_rx.take() else { return };
        let size = match rx.try_recv() {
            Err(TryRecvError::Empty) => {
                self.size_rx = Some((rel, rx));
                return;
            }
            Ok(size) => size,
            Err(TryRecvError::Disconnected) => None,
        };
        match size {
            Some(bytes) if bytes >= BIG_DOWNLOAD => self.big = Some((rel, bytes)),
            _ => {
                if let Err(e) = self.start_install(rel) {
                    self.last_error = Some(e);
                }
            }
        }
    }

    /// The Cancel button of a running install; the worker cleans up and reports back.
    fn cancel_install(&mut self) {
        if let Some(job) = &self.job {
            job.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// Environment variables of every active engine (`JAVA_HOME`, `GOROOT`, ...).
    fn tool_env(&self) -> Vec<(&'static str, PathBuf)> {
        let mut out: Vec<(&'static str, PathBuf)> = Vec::new();
        for engine in ENGINES {
            let Some(ver) = self.active(engine.kind) else { continue };
            for (name, value) in shims::env_of(engine.kind, &self.paths.app_dir(engine.kind, &ver)) {
                if !out.iter().any(|(n, _)| *n == name) {
                    out.push((name, value));
                }
            }
        }
        out
    }

    /// Which engine owns a shim this engine also declares (`dart`: Dart SDK before Flutter).
    fn shim_notes(&self, kind: Kind) -> Vec<String> {
        let active = |k: Kind| self.active(k).map(|v| self.paths.app_dir(k, &v));
        let targets = shims::targets(active, cfg!(windows));
        engines::get(kind)
            .shims
            .iter()
            .filter_map(|shim| {
                let owner = targets.iter().find(|t| t.name == shim.name)?.owner;
                (owner != kind).then(|| format!("the {} shim runs {} (installed); uninstall it to use this engine's own", shim.name, owner.label()))
            })
            .collect()
    }

    /// "<version>: <step>" while `kind` is installing.
    pub fn job_status(&self, kind: Kind) -> Option<String> {
        self.job
            .as_ref()
            .filter(|j| j.kind == kind)
            .map(|j| format!("{}: {}", j.version, j.progress))
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// The next text for the app's toast: a new error, a Stop result, an HTTPS hint.
    pub fn take_toast(&mut self) -> Option<String> {
        self.toasts.watch(self.last_error.as_deref());
        self.toasts.pending.take()
    }

    /// Reads the version list of `kind` from its source when the cache is missing or older
    /// than a day (`force`: now). Called only when a picker is open.
    fn ensure_index(&mut self, kind: Kind, force: bool) {
        if matches!(engines::get(kind).source().map(|s| &s.index), None | Some(Index::None)) {
            return;
        }
        let state = self.index.entry(kind).or_default();
        if state.rx.is_some() || (!force && catalog::now().saturating_sub(state.at) < catalog::CACHE_TTL) {
            return;
        }
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(catalog::fetch_index(kind));
        });
        state.rx = Some(rx);
        state.error = None;
    }

    /// True while a version list is being read.
    fn poll_indexes(&mut self) -> bool {
        let mut busy = false;
        let mut fresh: Vec<(Kind, Vec<Release>)> = Vec::new();
        for (kind, state) in self.index.iter_mut() {
            let Some(rx) = &state.rx else { continue };
            match rx.try_recv() {
                Ok(Ok(list)) => {
                    state.rx = None;
                    state.at = catalog::now();
                    fresh.push((*kind, list));
                }
                Ok(Err(e)) => {
                    state.rx = None;
                    state.error = Some(e);
                }
                Err(TryRecvError::Disconnected) => {
                    state.rx = None;
                    state.error = Some(String::from("the version list could not be read"));
                }
                Err(TryRecvError::Empty) => busy = true,
            }
        }
        for (kind, list) in fresh {
            if let Err(e) = catalog::save_cache(&self.paths.cache(kind), &list) {
                self.last_error = Some(e);
            }
            self.releases = merged(std::mem::take(&mut self.releases), list);
        }
        busy
    }

    fn check_ca(&mut self) {
        if !self.mkcert_ready() {
            return;
        }
        let paths = self.paths.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(Ok(ssl::ca_installed(&paths)));
        });
        self.ca_rx = Some(rx);
    }

    fn mkcert_exe(&self) -> PathBuf {
        engines::resolve(&self.paths.app_dir(Kind::Mkcert, ""), engines::get(Kind::Mkcert).exe)
    }

    /// Opens the Windows file dialog on a worker; the result arrives in `tick`.
    fn pick_file(&mut self) {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(platform::pick_file());
        });
        self.pick_rx = Some(rx);
    }

    fn install_local(&mut self, path: PathBuf) {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        match catalog::guess_file(&name) {
            Some((kind, version)) => {
                if let Err(e) = self.start_local_job(kind, version, path) {
                    self.last_error = Some(e);
                }
            }
            None => {
                self.file_form = Some(FileForm {
                    kind: catalog::guess_kind(&name).unwrap_or(Kind::Php),
                    path,
                    version: String::new(),
                    error: None,
                })
            }
        }
    }

    fn start_local_job(&mut self, kind: Kind, version: String, path: PathBuf) -> Result<(), String> {
        if self.job.is_some() {
            return Err(String::from("Another install is running"));
        }
        let single = !engines::get(kind).versioned;
        if !single && !catalog::valid_version(&version) {
            return Err(format!("\"{version}\" is not a version (digits and dots, e.g. 8.4.1)"));
        }
        if !single && self.versions(kind).contains(&version) {
            return Err(format!("{} {version} is already installed; uninstall it first", kind.label()));
        }
        self.job = Some(Job {
            kind,
            version: version.clone(),
            rx: fetch::spawn_install_file(kind, version, path, self.paths.clone()),
            progress: String::from("starting"),
            cancel: fetch::Cancel::default(),
        });
        Ok(())
    }

    /// The tool dirs a terminal gets in front of PATH: PHP, Composer, MySQL `bin`.
    /// PATH entries for a site's terminal and processes. A FrankenPHP site's `php` is the PHP
    /// FrankenPHP embeds (`php.exe` from its zip on Windows, the `bin/php` wrapper elsewhere);
    /// on Windows Composer's own `composer.bat` comes next so `composer` runs with that PHP too.
    fn site_tool_path(&self, site: &sites::Site) -> Vec<PathBuf> {
        if site.web == Web::Frankenphp && site.proxy.is_none() {
            if let Ok(dir) = self.frankenphp_root() {
                let mut out = vec![frankenphp::php_dir(&dir)];
                if cfg!(windows) && self.active(Kind::Composer).is_some() {
                    out.push(self.paths.app_dir(Kind::Composer, ""));
                }
                out.extend(self.tool_path(None));
                return out;
            }
        }
        self.tool_path(site.php_pool())
    }

    fn tool_path(&self, php: Option<&str>) -> Vec<PathBuf> {
        let mut out = Vec::new();
        if let Some(ver) = php {
            // A site's own PHP must win over the shim for the active one.
            out.push(self.paths.app_dir(Kind::Php, ver));
        }
        out.push(self.shim_dir());
        if php.is_none() {
            if let Some(ver) = self.active(Kind::Php) {
                out.push(self.paths.app_dir(Kind::Php, &ver));
            }
        }
        if self.active(Kind::Composer).is_some() {
            out.push(self.paths.app_dir(Kind::Composer, ""));
        }
        if let Some(ver) = self.active(Kind::Mysql) {
            out.push(self.paths.app_dir(Kind::Mysql, &ver).join("bin"));
        }
        out
    }

    /// (label, draft) of every port except the FastCGI base, and the base itself.
    fn draft_ports(&self) -> (Vec<(String, u16)>, u16) {
        let mut named = Vec::new();
        let mut base = self.port(engines::PHP_BASE);
        for ((_, port), value) in engines::ports().zip(&self.port_draft) {
            if port.key == engines::PHP_BASE {
                base = *value;
            } else {
                named.push((port.label.to_string(), *value));
            }
        }
        (named, base)
    }

    fn current_ports(&self) -> Vec<u16> {
        engines::ports().map(|(_, p)| self.port(p.key)).collect()
    }

    fn save_ports(&mut self, settings: &mut Settings) -> Result<(), String> {
        let (named, base) = self.draft_ports();
        engines::validate_ports(&named, base, &self.pool_versions())?;
        let draft: Vec<(&'static str, u16)> = engines::ports().map(|(_, p)| p.key).zip(self.port_draft.iter().copied()).collect();
        for (key, value) in &draft {
            settings.set_port(key, *value);
        }
        settings.save()?;
        let running = self.stack_running();
        self.ports = draft.into_iter().collect();
        if self.active(Kind::Apache).is_some() {
            self.write_apache()?;
        }
        if self.active(Kind::Nginx).is_some() {
            self.write_nginx()?;
        }
        if self.active(Kind::Frankenphp).is_some() {
            self.write_frankenphp()?;
        }
        for engine in ENGINES {
            let Run::Sql(sql) = engine.run else { continue };
            // A running server keeps its cnf until restart: graceful stop must still reach the old port.
            for ver in self.versions(engine.kind) {
                let datadir = self.paths.data_ver(engine.kind, &ver);
                if mysql::ini_path(sql, &datadir).is_file() && !self.sup.is_running(&svc_key(engine.kind, &ver)) {
                    mysql::write_ini(sql, &datadir, self.port(sql.port))?;
                    self.write_cnf_port(engine.kind, &ver)?;
                }
            }
        }
        self.ports_restart = running;
        self.recheck_ports(Duration::ZERO);
        Ok(())
    }

    fn restart_running(&mut self) -> Result<(), String> {
        let web = self.web_running();
        let services = self.running_services();
        self.stop_stack();
        let mut errors = Vec::new();
        if web {
            if let Err(e) = self.start_web() {
                errors.push(e);
            }
        }
        for (kind, ver) in services {
            if let Err(e) = self.start_engine(kind, &ver) {
                errors.push(e);
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("\n"))
        }
    }

    pub fn take_show_request(&self) -> bool {
        self.instance.take_show_request(&self.paths.root)
    }

    pub fn tick(&mut self, ctx: &egui::Context) {
        let index_busy = self.poll_indexes();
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
            let kind = self.job.take().map(|j| j.kind);
            match result {
                Ok(_) => {
                    self.last_error = None;
                    self.refresh();
                    if kind == Some(Kind::Mkcert) {
                        self.check_ca();
                    }
                }
                Err(e) if e == fetch::CANCELLED => self.notice = Some(e),
                Err(e) => self.last_error = Some(e),
            }
        }
        self.poll_size();
        if let Some(rx) = &self.env_rx {
            match rx.try_recv() {
                Ok(Ok(count)) => {
                    self.env_rx = None;
                    self.notice = Some(format!("{count} user environment variables written; reopen terminals to see them"));
                }
                Ok(Err(e)) => {
                    self.env_rx = None;
                    self.last_error = Some(e);
                }
                Err(TryRecvError::Disconnected) => self.env_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        self.poll_sql_job();
        self.poll_init_job();
        let wizard_busy = self.wizard_tick();
        if let Some(rx) = &self.ca_rx {
            match rx.try_recv() {
                Ok(Ok(trusted)) => {
                    self.ca_trusted = Some(trusted);
                    self.ca_rx = None;
                }
                Ok(Err(e)) => {
                    self.last_error = Some(e);
                    self.ca_rx = None;
                }
                Err(TryRecvError::Disconnected) => self.ca_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.path_rx {
            match rx.try_recv() {
                Ok(result) => {
                    self.path_rx = None;
                    match result {
                        Ok(on) => self.on_path = Some(on),
                        Err(e) => self.last_error = Some(e),
                    }
                }
                Err(TryRecvError::Disconnected) => self.path_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.folder_rx {
            match rx.try_recv() {
                Ok(picked) => {
                    self.folder_rx = None;
                    match (picked, self.form.as_mut()) {
                        (Ok(Some(dir)), Some(form)) => {
                            form.root = dir.display().to_string();
                            if form.host.trim().is_empty() {
                                form.host = default_host(&form.root);
                            }
                        }
                        (Err(e), _) => self.form_error(e),
                        _ => {}
                    }
                }
                Err(TryRecvError::Disconnected) => self.folder_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.pick_rx {
            match rx.try_recv() {
                Ok(picked) => {
                    self.pick_rx = None;
                    match picked {
                        Ok(Some(path)) => self.install_local(path),
                        Ok(None) => {}
                        Err(e) => self.last_error = Some(e),
                    }
                }
                Err(TryRecvError::Disconnected) => self.pick_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if self.job.is_some()
            || index_busy
            || self.size_rx.is_some()
            || self.env_rx.is_some()
            || self.sql_job.is_some()
            || self.init_job.is_some()
            || self.ca_rx.is_some()
            || self.pick_rx.is_some()
            || self.path_rx.is_some()
            || self.folder_rx.is_some()
            || wizard_busy
        {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        self.sup.tick();
        self.site_procs_tick(ctx);
        self.tunnels_tick(ctx);
        self.blockers_tick(ctx);
        if self.stack_running() {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
    }

    fn refresh(&mut self) {
        for kind in Kind::ALL {
            self.installed.insert(kind, fetch::installed(&self.paths, kind));
        }
        if let Err(e) = self.write_shims() {
            self.last_error = Some(e);
        }
    }

    fn shim_dir(&self) -> PathBuf {
        self.paths.root.join("bin")
    }

    /// `<root>\bin\*.cmd` pointing at the active versions.
    fn write_shims(&self) -> Result<(), String> {
        let active = |kind: Kind| self.active(kind).map(|v| self.paths.app_dir(kind, &v));
        let mut targets = shims::targets(active, cfg!(windows));
        // Not every version ships every tool (Node 25+ has no corepack).
        targets.retain(|t| t.argv.iter().all(|path| path.is_file()));
        // A unit test binary is not glint: its shims run the engines directly.
        let glint = if cfg!(test) { None } else { platform::self_exe().ok() };
        shims::write(&self.shim_dir(), &targets, glint.as_deref())
    }

    /// Reads (or, on an explicit click, changes) whether the shim dir is on the user PATH.
    fn path_job(&mut self, change: Option<bool>) {
        let dir = self.shim_dir();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(match change {
                Some(on) => shims::set_on_user_path(&dir, on),
                None => shims::on_user_path(&dir),
            });
        });
        self.path_rx = Some(rx);
    }

    fn show_error(&mut self, ui: &mut Ui, p: &Palette) {
        if let Some(error) = self.last_error.clone() {
            p.banner(p.danger_fill)
                .show_glass(ui, p, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(error).color(p.text).size(11.0));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if action_button(ui, "Dismiss", Icon::Close, false, p, true).clicked() {
                                self.last_error = None;
                            }
                        });
                    });
                });
            ui.add_space(10.0);
        }
    }

    fn show_notice(&mut self, ui: &mut Ui, p: &Palette) {
        if let Some(notice) = self.notice.clone() {
            p.banner(p.success_fill).show_glass(ui, p, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(notice).color(p.text).size(11.0));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ghost_button(ui, "Dismiss", Icon::Close, p).clicked() {
                            self.notice = None;
                        }
                    });
                });
            });
            ui.add_space(10.0);
        }
    }

    fn path_card(&mut self, ui: &mut Ui, p: &Palette) {
        card(ui, p, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let hint = format!("php, composer, mysql and more as shims in {}", self.shim_dir().display());
                ui.vertical(|ui| card_title(ui, "Command line", &hint, p));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.path_rx.is_some() {
                        ui.label(RichText::new("checking PATH").color(p.faint).size(10.5));
                    } else if self.on_path == Some(true) {
                        if ghost_button(ui, "Remove from PATH", Icon::Close, p).clicked() {
                            self.path_job(Some(false));
                        }
                        badge(ui, "On PATH", p.success_fill, p);
                    } else {
                        if action_button(ui, "Add to PATH", Icon::Plus, false, p, true).clicked() {
                            self.path_job(Some(true));
                        }
                        badge(ui, "Not on PATH", p.idle_fill, p);
                    }
                });
            });
            ui.label(
                RichText::new("Changes the user PATH only. Reopen terminals afterwards.")
                    .color(p.faint)
                    .size(10.5),
            );
            // Shims and the glint Terminal already set these; writing them for the whole user
            // account is a separate choice.
            // Never RUSTUP_HOME/CARGO_HOME: user-wide they would take over the user's own rustup.
            let vars: Vec<_> = self.tool_env().into_iter().filter(|(k, _)| !matches!(*k, "RUSTUP_HOME" | "CARGO_HOME")).collect();
            if !vars.is_empty() {
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Also set user environment variables:").color(p.muted).size(11.0));
                    for (name, value) in &vars {
                        ui.label(RichText::new(format!("{name}={}", value.display())).color(p.text).size(10.5));
                    }
                });
                ui.horizontal(|ui| {
                    if self.env_rx.is_some() {
                        ui.label(RichText::new("writing…").color(p.faint).size(10.5));
                    } else if ghost_button(ui, "Write these to my user environment", Icon::Check, p).clicked() {
                        let (tx, rx) = mpsc::channel();
                        std::thread::spawn(move || {
                            let _ = tx.send(shims::set_user_env(&vars).map(|()| vars.len()));
                        });
                        self.env_rx = Some(rx);
                    }
                    ui.label(RichText::new("Optional. Only this button writes them (HKCU\\Environment); nothing else does.").color(p.faint).size(10.5));
                });
            }
        });
    }

    fn file_form_card(&mut self, ui: &mut Ui, p: &Palette) {
        let mut install = false;
        let mut cancel = false;
        if let Some(form) = self.file_form.as_mut() {
            card(ui, p, |ui| {
                ui.set_width(ui.available_width());
                card_title(ui, "Install from file", "glint could not tell the engine and version from the file name", p);
                ui.add_space(8.0);
                ui.label(RichText::new(form.path.display().to_string()).color(p.text).size(11.0));
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt("file-kind")
                        .selected_text(form.kind.label())
                        .show_ui(ui, |ui| {
                            for kind in Kind::ALL {
                                ui.selectable_value(&mut form.kind, kind, kind.label());
                            }
                        });
                    ui.add(
                        egui::TextEdit::singleline(&mut form.version)
                            .hint_text("version, e.g. 8.4.1")
                            .desired_width(160.0),
                    );
                    if action_button(ui, "Install", Icon::Check, false, p, true).clicked() {
                        install = true;
                    }
                    if ghost_button(ui, "Cancel", Icon::Close, p).clicked() {
                        cancel = true;
                    }
                });
                if let Some(error) = &form.error {
                    ui.label(RichText::new(error).color(p.danger).size(11.0));
                }
            });
            ui.add_space(12.0);
        }
        if cancel {
            self.file_form = None;
        }
        if install {
            if let Some(form) = self.file_form.take() {
                let version = form.version.trim().to_string();
                if let Err(e) = self.start_local_job(form.kind, version, form.path.clone()) {
                    self.file_form = Some(FileForm { error: Some(e), ..form });
                }
            }
        }
    }

    /// "glint's CA is not trusted" with Install CA (Sites page; Dashboard while a site has SSL).
    pub fn ca_banner(&mut self, ui: &mut Ui, p: &Palette) {
        if !self.mkcert_ready() || self.ca_trusted != Some(false) {
            return;
        }
        p.banner(p.warning_fill)
            .show_glass(ui, p, |ui| {
                ui.horizontal(|ui| {
                    let label = ui.label(
                        RichText::new("glint's local CA is not trusted yet; HTTPS sites will show a browser warning.")
                            .color(p.text)
                            .size(11.0),
                    );
                    if let Some(note) = ssl::trust_note(&self.paths) {
                        label.on_hover_text(note);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if self.ca_rx.is_none()
                            && action_button(ui, "Install CA", Icon::Check, false, p, true).clicked()
                        {
                            // mkcert -install makes Windows show its own confirmation dialog.
                            let (mkcert, paths) = (self.mkcert_exe(), self.paths.clone());
                            let (tx, rx) = mpsc::channel();
                            std::thread::spawn(move || {
                                let _ = tx.send(ssl::install_ca(&mkcert, &paths).map(|_| ssl::ca_installed(&paths)));
                            });
                            self.ca_rx = Some(rx);
                        }
                    });
                });
            });
        ui.add_space(8.0);
    }

    pub fn show_sites(&mut self, ui: &mut Ui, p: &Palette) {
        let p = *p;
        if let Some(error) = self.sites_error.clone() {
            p.banner(p.danger_fill)
                .show_glass(ui, &p, |ui| {
                    ui.label(RichText::new(error).color(p.text).size(11.0));
                });
            ui.add_space(8.0);
        }
        if !self.conflicts.is_empty() {
            p.banner(p.warning_fill)
                .show_glass(ui, &p, |ui| {
                    ui.label(
                        RichText::new(format!(
                            "hosts file also maps {} outside glint's block",
                            self.conflicts.join(", ")
                        ))
                        .color(p.text)
                        .size(11.0),
                    );
                });
            ui.add_space(8.0);
        }

        self.ca_banner(ui, &p);
        self.show_error(ui, &p);
        self.show_notice(ui, &p);
        let mut action = None;
        let mut tool = None;
        card(ui, &p, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| card_title(ui, "Sites", "Local *.test sites and their PHP versions", &p));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if action_button(ui, "Add site", Icon::Plus, false, &p, true).clicked() {
                        action = Some(SiteAction::Add);
                    }
                    if self.new_project.is_none() && ghost_button(ui, "New project", Icon::Folder, &p).clicked() {
                        self.new_project = Some(newproj::NewProject::new());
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
                empty_hint(ui, Icon::Link, "No sites yet", "Add one to generate a vhost and hosts entry.", &p);
            }
            let targets: Vec<String> = self.sites.iter().filter_map(|s| s.proxy.as_ref().map(|x| x.target.clone())).collect();
            if !targets.is_empty() {
                ui.ctx().request_repaint_after(Duration::from_secs(3));
            }
            self.upstreams.poll(targets);
            let fp_php = self.embedded_php_label();
            for (idx, site) in self.sites.iter().enumerate() {
                ui.horizontal(|ui| {
                    // The site's own web server: the stack can run without it.
                    let kind = site.web.kind();
                    if self.sup.is_running(kind.slug()) {
                        badge(ui, "Running", p.success_fill, &p);
                    } else if self.is_installed(kind) {
                        badge(ui, "Stopped", p.idle_fill, &p).on_hover_text(format!("{} is not running; start the stack", site.web.label()));
                    } else {
                        badge(ui, &format!("No {}", site.web.label()), p.warning_fill, &p).on_hover_text(format!("{} is not installed; install it in Environment, or pick another web server with Edit", site.web.label()));
                    }
                    if let Some(proxy) = site.proxy.as_ref().filter(|x| self.upstreams.is_down(&x.target)) {
                        badge(ui, "upstream down", p.danger_fill, &p).on_hover_text(format!("Nothing answers at {}; start the dev server", proxy.target));
                    }
                    if let Some(url) = self.tunnel(&site.host).and_then(|t| t.url.as_ref()) {
                        badge(ui, "shared", p.success_fill, &p).on_hover_text(url);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if self.confirm_site.as_deref() == Some(site.host.as_str()) {
                            if ghost_button(ui, "Cancel", Icon::Close, &p).clicked() {
                                action = Some(SiteAction::CancelDelete);
                            }
                            if action_button(ui, "Delete site", Icon::Trash, true, &p, true)
                                .on_hover_text("Removes the site from glint and its hosts line; the project folder stays")
                                .clicked()
                            {
                                action = Some(SiteAction::Delete(idx));
                            }
                        } else {
                            // Three controls, so the address keeps its room: the rest is one click away.
                            egui::ComboBox::from_id_salt(("site-more", idx)).selected_text("More").width(64.0).show_ui(ui, |ui| {
                                if ui.selectable_label(false, "Terminal in the project folder").clicked() {
                                    action = Some(SiteAction::Terminal(idx));
                                }
                                if ui.selectable_label(false, "Send mail to Mailpit…").clicked() {
                                    tool = Some(sitetools::ToolAction::Toggle(site.host.clone(), sitetools::Tool::Mail));
                                }
                                if ui.selectable_label(false, "Share on the internet…").clicked() {
                                    tool = Some(sitetools::ToolAction::Toggle(site.host.clone(), sitetools::Tool::Share));
                                }
                                if ui
                                    .selectable_label(false, "Export glint.json")
                                    .on_hover_text("Write this site's versions, server and processes to glint.json in the project folder (glint env up reads it)")
                                    .clicked()
                                {
                                    action = Some(SiteAction::Export(idx));
                                }
                                ui.separator();
                                if ui.selectable_label(false, RichText::new("Delete site…").color(p.danger)).clicked() {
                                    action = Some(SiteAction::AskDelete(site.host.clone()));
                                }
                            });
                            if ghost_button(ui, "Edit", Icon::Settings, &p).clicked() {
                                action = Some(SiteAction::Edit(idx));
                            }
                            if action_button(ui, "Open", Icon::External, false, &p, true).on_hover_text("Open the site in the browser").clicked() {
                                action = Some(SiteAction::Open(idx));
                            }
                        }
                        // Buttons first, then the texts in the space that is left: long paths are cut, not overlapped.
                        ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
                            let url = self.site_http(site);
                            ui.add(egui::Label::new(RichText::new(url).color(p.text).font(super::theme::bold(12.5))).truncate());
                            let kind = match &site.proxy {
                                Some(proxy) => format!("proxy to {}", proxy.short()),
                                None if site.web == Web::Frankenphp => {
                                    format!("{fp_php}{}", if site.worker { " — worker mode" } else { "" })
                                }
                                None if site.php.is_empty() => String::from("default PHP"),
                                None => format!("PHP {}", site.php),
                            };
                            let detail = format!(
                                "{} — {kind}{} — {}",
                                site.web.label(),
                                if site.ssl { " — HTTPS" } else { "" },
                                site.root.display()
                            );
                            ui.add(egui::Label::new(RichText::new(&detail).color(p.faint).size(10.0)).truncate()).on_hover_text(detail);
                        });
                    });
                });
                if let Some(act) = self.site_tool_ui(ui, &p, idx, site) {
                    tool = Some(act);
                }
                if idx + 1 < self.sites.len() {
                    ui.separator();
                }
            }
        });

        self.new_project_ui(ui, &p);
        let mkcert_ready = self.mkcert_ready();
        let php_versions = self.php_options();
        // The last flag: installed, or installable on this OS.
        let web_note: Vec<(Web, bool, u16, bool)> = Web::ALL
            .into_iter()
            .map(|w| (w, self.is_installed(w.kind()), self.web_ports(w).0, self.is_installed(w.kind()) || engines::get(w.kind()).source().is_some()))
            .collect();
        let fp_label = self.embedded_php_label();
        let fp_dir = self.frankenphp_root().ok().filter(|d| d.is_dir());
        let env_paths = self.paths.clone();
        let mut octane_action: Option<OctaneAction> = None;
        let was_running = self.octane_task.as_ref().is_some_and(|t| t.done.is_none());
        let task_running = self.octane_task.as_mut().is_some_and(octane::Task::poll);
        if task_running {
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        }
        // Finished this frame: the form re-reads the project.
        let task_done = was_running && !task_running;
        let task_view = self.octane_task.as_ref().map(|t| (t.title.clone(), t.lines.clone(), t.done));
        // Swoole: never on Windows; elsewhere only when the site's PHP has the extension (`php -m`).
        let swoole_check = self.form.as_ref().filter(|f| f.probe.as_ref().is_some_and(|(_, s, _)| matches!(s.server(), Some("swoole" | "openswoole")))).map(|f| {
            let php = if f.php.is_empty() { self.active(Kind::Php).unwrap_or_default() } else { f.php.clone() };
            let modules = if cfg!(windows) { Vec::new() } else { phpini::builtin_modules(&self.paths.app_dir(Kind::Php, &php)) };
            octane::swoole_support(cfg!(windows), &modules)
        });
        let mut form_action = None;
        if let Some(form) = self.form.as_mut() {
            ui.add_space(12.0);
            card(ui, &p, |ui| {
                ui.set_width(ui.available_width());
                card_title(
                    ui,
                    if form.index.is_some() { "Edit site" } else { "Add site" },
                    if form.proxy.on {
                        "Host name, the dev server it forwards to, and web server"
                    } else {
                        "Host name, document root, web server and PHP version"
                    },
                    &p,
                );
                ui.add_space(10.0);
                egui::Grid::new("site-form")
                    .num_columns(2)
                    .spacing([18.0, 10.0])
                    .show(ui, |ui| {
                        ui.label(RichText::new("Type").color(p.muted).size(11.0));
                        ui.horizontal(|ui| {
                            ui.radio_value(&mut form.proxy.on, false, "PHP");
                            ui.add_space(8.0);
                            ui.radio_value(&mut form.proxy.on, true, "Proxy to a dev server")
                                .on_hover_text("Vite, Next.js, Nuxt, Bun, Flutter web, Reverb: name.test forwards to its port, WebSockets included");
                        });
                        ui.end_row();

                        ui.label(RichText::new("Host").color(p.muted).size(11.0));
                        ui.add(
                            egui::TextEdit::singleline(&mut form.host)
                                .margin(egui::Margin::symmetric(8, 5))
                                .hint_text("app.test")
                                .desired_width(320.0),
                        );
                        ui.end_row();

                        ui.label(RichText::new("Folder").color(p.muted).size(11.0));
                        ui.horizontal(|ui| {
                            let root_edit = ui.add(
                                egui::TextEdit::singleline(&mut form.root)
                                .margin(egui::Margin::symmetric(8, 5))
                                    .hint_text(match (cfg!(windows), form.proxy.on) {
                                        (true, true) => "D:/projects/app (optional)",
                                        (true, false) => "D:/projects/app/public",
                                        (false, true) => "/path/to/app (optional)",
                                        (false, false) => "/path/to/app/public",
                                    })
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
                        form.fw.sync(&form.root);
                        form.proxy.sync(&form.root, form.fw.detected, form.index.is_none());
                        // Octane state and required extensions follow the folder (and a finished install).
                        let folder = form.root.trim().to_string();
                        if form.probe.as_ref().is_none_or(|(f, _, _)| *f != folder) || task_done {
                            let dir = std::path::Path::new(&folder);
                            form.probe = Some((folder.clone(), octane::detect(dir), octane::required_exts(dir)));
                        }
                        if form.proxy.on {
                            proxy_rows(ui, &p, &mut form.proxy);
                        } else if form.web == Web::Frankenphp {
                            if let Some(e) = form.fw.row(ui, &p) {
                                form.error = Some(e);
                            }
                            ui.label(RichText::new("PHP").color(p.muted).size(11.0));
                            ui.label(RichText::new(&fp_label).color(p.text).size(11.5))
                                .on_hover_text("FrankenPHP runs its own PHP; the site's terminal and processes use it too (php, composer)");
                            ui.end_row();
                            let docroot = form.fw.resolve(std::path::Path::new(&folder));
                            let has_worker = frankenphp::worker_script(&docroot).is_file();
                            ui.label(RichText::new("Worker").color(p.muted).size(11.0));
                            ui.vertical(|ui| {
                                let mut on = form.worker && has_worker;
                                if ui.add_enabled(has_worker, egui::Checkbox::new(&mut on, "Worker mode (Laravel Octane)")).changed() {
                                    form.worker = on;
                                }
                                if !has_worker {
                                    ui.label(
                                        RichText::new(format!("Needs public/{}: run php artisan octane:install --server=frankenphp", frankenphp::WORKER))
                                            .color(p.faint)
                                            .size(10.0),
                                    );
                                }
                            });
                            ui.end_row();
                        } else {
                            if let Some(e) = form.fw.row(ui, &p) {
                                form.error = Some(e);
                            }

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
                        }

                        ui.label(RichText::new("Web server").color(p.muted).size(11.0));
                        ui.horizontal(|ui| {
                            for (web, installed, port, usable) in &web_note {
                                let text = if *installed {
                                    format!("{} (port {port})", web.label())
                                } else if *usable {
                                    format!("{} (not installed)", web.label())
                                } else {
                                    format!("{} (not on this OS yet)", web.label())
                                };
                                // A site that already uses it keeps its choice selectable.
                                ui.add_enabled(*usable || form.web == *web, egui::RadioButton::new(form.web == *web, text)).clicked().then(|| form.web = *web);
                                ui.add_space(8.0);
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
                if form.proxy.on {
                    ui.add_space(6.0);
                    vite_note(ui, &p, &form.host);
                } else if form.web != Web::Apache {
                    ui.add_space(6.0);
                    let label = form.web.label();
                    ui.label(
                        RichText::new(format!("{label} ignores .htaccess: rewrite rules, redirects and access rules in it do not apply. Routing through index.php (Laravel, CodeIgniter) works; put anything else in this site's custom include (Environment > {label} > Files)."))
                            .color(p.warning)
                            .size(10.5),
                    );
                }
                let (octane_state, required) = form.probe.as_ref().map(|(_, s, r)| (s.clone(), r.clone())).unwrap_or((octane::State::Missing, Vec::new()));
                if form.web == Web::Frankenphp && !form.proxy.on && !required.is_empty() {
                    if let Some(dir) = &fp_dir {
                        let missing = octane::missing_exts(&required, &frankenphp::extensions(dir, &env_paths));
                        if !missing.is_empty() {
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new(format!(
                                    "composer.json requires ext-{} that FrankenPHP's PHP does not load. Enable it in FrankenPHP's php.ini (Environment > FrankenPHP > Files) if the build ships it, or use Apache/Nginx with a PHP that has it.",
                                    missing.join(", ext-")
                                ))
                                .color(p.warning)
                                .size(10.5),
                            );
                        }
                    }
                }
                if form.fw.detected == Some(framework::Framework::Laravel) {
                    ui.add_space(8.0);
                    octane_action = octane_panel(ui, &p, form, &octane_state, task_running, task_view.as_ref(), swoole_check.as_ref());
                }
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

        if let Some(octane) = octane_action {
            form_action = Some(FormAction::Octane(octane));
        }
        if let Some(act) = tool {
            self.site_tool_act(act);
        }
        match action {
            Some(SiteAction::Add) => self.begin_add_site(),
            Some(SiteAction::Edit(idx)) => {
                if let Some(site) = self.sites.get(idx) {
                    let (root, fw) = if site.proxy.is_some() {
                        // A proxy site's root is the project folder itself.
                        let folder = site.root.display().to_string();
                        let mut fw = framework::RootPick::default();
                        fw.sync(&folder);
                        (folder, fw)
                    } else {
                        framework::RootPick::for_site(&site.root)
                    };
                    let command = self.site_procs.defs.iter().find(|d| d.host == site.host).map(|d| d.command.clone());
                    self.form = Some(Form {
                        index: Some(idx),
                        host: site.host.clone(),
                        root,
                        php: if site.php.is_empty() { self.active(Kind::Php).unwrap_or_default() } else { site.php.clone() },
                        ssl: site.ssl,
                        web: site.web,
                        error: None,
                        fw,
                        proxy: ProxyForm::from_site(site, command),
                        worker: site.worker,
                        probe: None,
                    });
                }
            }
            Some(SiteAction::AskDelete(host)) => self.confirm_site = Some(host),
            Some(SiteAction::CancelDelete) => self.confirm_site = None,
            Some(SiteAction::Delete(idx)) => {
                self.confirm_site = None;
                if let Some(error) = &self.sites_error {
                    self.last_error = Some(format!("{error} (fix or delete the file first)"));
                } else if idx < self.sites.len() {
                    let host = self.sites.remove(idx).host;
                    self.tunnels.retain(|t| t.host != host);
                    // Deleted from disk first; keep it gone and retry hosts via the button.
                    match self.commit_sites() {
                        Ok(()) => self.last_error = None,
                        Err(e) => self.last_error = Some(e),
                    }
                }
            }
            Some(SiteAction::Terminal(idx)) => {
                if let Some(site) = self.sites.get(idx) {
                    // A Laravel-style `public` docroot opens the project folder above it.
                    let dir = match site.root.file_name().and_then(|n| n.to_str()) {
                        Some("public") => site.root.parent().unwrap_or(&site.root).to_path_buf(),
                        _ => site.root.clone(),
                    };
                    let result = if dir.as_os_str().is_empty() {
                        Err(format!("{} has no project folder", site.host))
                    } else {
                        super::spawn_terminal(&dir, &self.site_tool_path(site), &self.tool_env())
                    };
                    if let Err(e) = result {
                        self.last_error = Some(e);
                    }
                }
            }
            Some(SiteAction::Open(idx)) => {
                if let Some(site) = self.sites.get(idx) {
                    let _ = open_path(&PathBuf::from(format!("{}/", self.site_url(site))));
                }
            }
            Some(SiteAction::Export(idx)) => match project::export(self, idx) {
                Ok(path) => self.notice = Some(format!("Wrote {}", path.display())),
                Err(e) => self.last_error = Some(e),
            },
            None => {}
        }

        match form_action {
            Some(FormAction::Save) => self.save_form(),
            Some(FormAction::Cancel) => self.form = None,
            Some(FormAction::Octane(OctaneAction::CloseLog)) => self.octane_task = None,
            Some(FormAction::Octane(OctaneAction::Install(server))) => self.start_octane_install(server),
            Some(FormAction::Browse) => {
                if let (Some(form), None) = (self.form.as_ref(), self.folder_rx.as_ref()) {
                    let start = form.root.trim().to_string();
                    let (tx, rx) = mpsc::channel();
                    std::thread::spawn(move || {
                        let _ = tx.send(platform::pick_folder(&start));
                    });
                    self.folder_rx = Some(rx);
                }
            }
            None => {}
        }
        self.show_site_procs(ui, &p);
    }

    fn sites_path(&self) -> PathBuf {
        super::config::config_dir().join("sites.tsv")
    }

    /// Runs the Octane install commands in the form's folder with the PATH its site would get
    /// (the form's PHP, or FrankenPHP's), output in the form's log panel.
    fn start_octane_install(&mut self, server: &'static str) {
        let Some(form) = self.form.as_ref() else { return };
        let folder = PathBuf::from(form.root.trim());
        if !folder.is_dir() {
            self.form_error(String::from("Choose the Laravel project folder first"));
            return;
        }
        let site = sites::Site {
            host: String::new(),
            root: folder.clone(),
            php: form.php.clone(),
            ssl: false,
            web: form.web,
            proxy: None,
            worker: false,
        };
        let path = platform::prepend_path(&std::env::var_os("PATH").unwrap_or_default(), &self.site_tool_path(&site));
        let envs: Vec<(&'static str, std::ffi::OsString)> = self.tool_env().into_iter().map(|(k, v)| (k, v.into_os_string())).collect();
        self.octane_task = Some(octane::Task::spawn(format!("Octane for {server}"), folder, octane::install_commands(server), move |line| {
            let mut cmd = siteprocs::shell(line);
            cmd.env("PATH", &path).envs(envs.iter().map(|(k, v)| (*k, v.clone())));
            cmd
        }));
    }

    /// "PHP 8.6.0 built in (FrankenPHP 1.14.0)" for the active FrankenPHP.
    fn embedded_php_label(&self) -> String {
        let Some(ver) = self.active(Kind::Frankenphp) else {
            return String::from("PHP built into FrankenPHP (not installed yet)");
        };
        match frankenphp::embedded_php(&self.paths.app_dir(Kind::Frankenphp, &ver), &self.paths) {
            Some(php) => format!("PHP {php} built in (FrankenPHP {ver})"),
            None => format!("PHP built in (FrankenPHP {ver})"),
        }
    }

    fn php_options(&self) -> Vec<String> {
        let mut versions = self.versions(Kind::Php);
        if let Some(form) = self.form.as_ref() {
            if !form.php.is_empty() && !versions.iter().any(|v| v == &form.php) {
                versions.push(form.php.clone());
            }
        }
        versions
    }

    fn cert_for(&self, host: &str) -> Option<(PathBuf, PathBuf)> {
        let (cert, key) = ssl::cert_paths(&self.paths, host);
        (cert.is_file() && key.is_file()).then_some((cert, key))
    }

    /// Issues missing certificates for HTTPS sites; without mkcert they stay HTTP-only.
    fn ensure_certs(&self) -> Result<(), String> {
        let mkcert = self.mkcert_exe();
        if !mkcert.is_file() {
            return Ok(());
        }
        for site in self.sites.iter().filter(|s| s.ssl) {
            ssl::ensure_cert(&mkcert, &self.paths, &site.host)?;
        }
        Ok(())
    }

    /// Does an Apache site serve HTTPS (so Apache needs its HTTPS port)?
    fn ssl_active(&self) -> bool {
        self.sites
            .iter()
            .any(|site| site.web == Web::Apache && site.ssl && self.cert_for(&site.host).is_some())
    }

    fn mkcert_ready(&self) -> bool {
        self.is_installed(Kind::Mkcert)
    }

    fn host_list(&self) -> Vec<String> {
        self.sites.iter().map(|site| site.host.clone()).collect()
    }

    /// Four php-cgi ports on Windows; one php-fpm master (the first port) on Linux/macOS.
    fn php_ports(&self, version: &str) -> Vec<u16> {
        let first = php_first_port(version, self.port(engines::PHP_BASE));
        let count = if cfg!(windows) { 4 } else { 1 };
        (0..count).map(|i| first + i as u16).collect()
    }

    fn apache_root(&self) -> Result<PathBuf, String> {
        let version = self
            .active(Kind::Apache)
            .ok_or_else(|| String::from("Install Apache first"))?;
        Ok(self.paths.app_dir(Kind::Apache, &version))
    }

    fn write_apache(&self) -> Result<(), String> {
        let root = self.apache_root()?;
        self.ensure_certs()?;
        // Linux/macOS run the system httpd (linked into `root`) with php-fpm.
        let unix = (!cfg!(windows)).then(|| apache::UnixLayout::detect(&root, &self.paths));
        apache::write_all(
            &root,
            &self.paths,
            &self.sites,
            |version| self.php_ports(version),
            self.port("apache_http"),
            self.port("apache_https"),
            |host| self.cert_for(host),
            unix.as_ref(),
        )
    }
    fn commit_sites(&mut self) -> Result<(), String> {
        if let Some(error) = &self.sites_error {
            return Err(format!("{error} (fix or delete the file first)"));
        }
        sites::save(&self.sites_path(), &self.sites)?;
        // Every site needs its server's config; a server no site uses is rewritten when installed.
        for web in Web::ALL {
            let used = self.sites.iter().any(|s| s.web == web);
            if !used && !self.is_installed(web.kind()) {
                continue;
            }
            match web {
                Web::Apache => self.write_apache()?,
                Web::Nginx => self.write_nginx()?,
                Web::Frankenphp => self.write_frankenphp()?,
            }
        }
        if self.host_list() != self.applied_hosts {
            self.sync_hosts()?;
        }
        if self.sup.is_running("apache") {
            self.sup.stop("apache", None, Duration::from_secs(3));
            self.start_apache()?;
        }
        if self.sup.is_running("nginx") {
            self.stop_nginx();
            self.start_nginx()?;
        }
        if self.sup.is_running("frankenphp") {
            self.stop_frankenphp();
            self.start_frankenphp()?;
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
        let typed = PathBuf::from(form.root.trim());
        let proxy = if form.proxy.on {
            // The folder is optional: it is where the dev command runs.
            if !form.root.trim().is_empty() && !typed.is_dir() {
                self.form_error(format!("{} is not a folder", typed.display()));
                return;
            }
            let command = form.proxy.command.trim();
            if form.proxy.run && !command.is_empty() && form.root.trim().is_empty() {
                self.form_error(format!("Choose the project folder `{command}` runs in, or untick Add as a site process"));
                return;
            }
            match sites::normalize_target(&form.proxy.target) {
                Ok(target) => Some(sites::Proxy { target, rewrite_host: form.proxy.rewrite_host }),
                Err(e) => {
                    self.form_error(e);
                    return;
                }
            }
        } else {
            None
        };
        let root = if proxy.is_some() {
            typed
        } else {
            if form.root.trim().is_empty() {
                self.form_error(String::from("Choose the site folder"));
                return;
            }
            if !typed.is_dir() {
                self.form_error(format!("{} is not a folder", typed.display()));
                return;
            }
            let root = form.fw.resolve(&typed);
            if !root.is_dir() {
                self.form_error(format!("Document root {} is not a folder", root.display()));
                return;
            }
            // FrankenPHP runs the PHP it embeds.
            if form.php.is_empty() && form.web != Web::Frankenphp {
                self.form_error(String::from("Select a PHP version"));
                return;
            }
            root
        };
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
            host: host.clone(),
            root,
            php: if proxy.is_some() || form.web == Web::Frankenphp { String::new() } else { form.php.clone() },
            ssl: form.ssl && self.mkcert_ready(),
            web: form.web,
            worker: form.worker && form.web == Web::Frankenphp && proxy.is_none(),
            proxy,
        };
        // The dev command becomes a site process unless the site already runs it.
        let command = form.proxy.command.trim().to_string();
        if site.proxy.is_some() && form.proxy.run && !command.is_empty() {
            let def = siteprocs::ProcDef { host, command, with_site: true };
            if !self.site_procs.defs.iter().any(|d| d.key() == def.key()) {
                self.site_procs.defs.push(def);
                self.site_procs_save();
            }
        }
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
                // Saving made its certificate; an untrusted CA means a browser warning.
                if self.sites[index].ssl && self.ca_trusted == Some(false) {
                    self.toasts.push(format!("Browsers will warn on https://{} until you click Install CA (top of the Sites page)", self.sites[index].host));
                }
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
        let httpd = engines::resolve(&root, engines::get(Kind::Apache).exe);
        if !httpd.is_file() {
            return Err(format!("{} is missing", httpd.display()));
        }
        let conf = self.paths.conf_apache().join("httpd.conf");
        // Unix: `-d` because a system httpd's compiled-in root is not glint's, and
        // `-DFOREGROUND` or it daemonizes and leaves the supervisor.
        let unix_args: Vec<std::ffi::OsString> = if cfg!(windows) {
            Vec::new()
        } else {
            vec!["-d".into(), self.paths.conf_apache().into_os_string(), "-DFOREGROUND".into()]
        };
        let mut check = Command::new(&httpd);
        check.args(&unix_args).arg("-t").arg("-f").arg(&conf);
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
        let mut ports = vec![self.port("apache_http")];
        if self.ssl_active() {
            ports.push(self.port("apache_https"));
        }
        let mut cmd = Command::new(&httpd);
        cmd.args(&unix_args).arg("-f").arg(&conf).current_dir(&root);
        self.sup.start(procs::Svc::Apache, cmd, &ports)
    }

    fn pool_versions(&self) -> Vec<String> {
        let mut versions = self.versions(Kind::Php);
        for php in self.sites.iter().filter_map(|site| site.php_pool()) {
            if !versions.iter().any(|v| v == php) {
                versions.push(php.to_string());
            }
        }
        versions
    }
}

impl Drop for EnvState {
    /// `Supervisor`'s own Drop kills; databases and graceful services must shut down cleanly first.
    fn drop(&mut self) {
        for (kind, ver) in self.running_services() {
            self.stop_engine(kind, &ver);
        }
        self.stop_nginx();
    }
}

fn set_port_line(cnf: &str, port: u16) -> String {
    cnf.lines()
        .map(|line| if line.starts_with("port=") { format!("port={port}") } else { line.to_string() })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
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

/// The site form rows of a proxy site (grid cells: label, then field).
fn proxy_rows(ui: &mut Ui, p: &Palette, form: &mut ProxyForm) {
    ui.label(RichText::new("Forward to").color(p.muted).size(11.0));
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut form.target)
                .margin(egui::Margin::symmetric(8, 5))
                .hint_text("5173 or http://127.0.0.1:5173")
                .desired_width(240.0),
        );
        if let Some(dev) = &form.dev {
            badge(ui, &format!("{} :{}", dev.label, dev.port), p.accent, p)
                .on_hover_text("Detected from package.json, vite.config or pubspec.yaml");
        }
    });
    ui.end_row();

    ui.label(RichText::new("Host header").color(p.muted).size(11.0));
    ui.checkbox(&mut form.rewrite_host, "Rewrite Host header to target")
        .on_hover_text("Send the target's host:port instead of the site name, for dev servers that refuse unknown hosts");
    ui.end_row();

    let port = sites::normalize_target(&form.target)
        .ok()
        .and_then(|target| sites::Proxy { target, rewrite_host: false }.parts().map(|(_, _, port)| port))
        .or(form.dev.as_ref().map(|d| d.port))
        .unwrap_or(3000);
    ui.label(RichText::new("Dev command").color(p.muted).size(11.0));
    ui.horizontal(|ui| {
        egui::ComboBox::from_id_salt("site-proxy-preset").selected_text("Preset").show_ui(ui, |ui| {
            for (label, template) in framework::DEV_PRESETS {
                let command = framework::dev_command(template, port);
                if ui.selectable_label(form.command == command, format!("{label}: {command}")).clicked() {
                    form.command = command;
                }
            }
        });
        ui.add(
            egui::TextEdit::singleline(&mut form.command)
                .margin(egui::Margin::symmetric(8, 5))
                .hint_text("custom command, e.g. node server.js")
                .desired_width(260.0),
        );
    });
    ui.end_row();

    ui.label("");
    ui.checkbox(&mut form.run, "Add as a site process (runs in the folder, starts with the stack)");
    ui.end_row();
}

/// Vite 6+ checks the Host header; the line to paste into vite.config, with a copy button.
enum OctaneAction {
    /// `composer require laravel/octane` + `octane:install --server=<x>`.
    Install(&'static str),
    CloseLog,
}

/// The Octane block of a Laravel site's form: its state, install buttons, how to run it with
/// the chosen web server, and the output of the last install.
fn octane_panel(
    ui: &mut Ui,
    p: &Palette,
    form: &mut Form,
    state: &octane::State,
    running: bool,
    task: Option<&(String, Vec<String>, Option<bool>)>,
    swoole: Option<&Result<(), String>>,
) -> Option<OctaneAction> {
    let mut action = None;
    ui.horizontal(|ui| {
        ui.label(RichText::new(state.label()).color(p.text).size(11.5));
        ui.add_space(8.0);
        for (label, server) in [("Install Octane for FrankenPHP", "frankenphp"), ("Install Octane for RoadRunner", "roadrunner")] {
            if ui.add_enabled(!running && state.server() != Some(server), egui::Button::new(label))
                .on_hover_text(octane::install_commands(server).join("\n"))
                .clicked()
            {
                action = Some(OctaneAction::Install(server));
            }
        }
    });
    match state.server() {
        Some("frankenphp") => {
            ui.label(RichText::new("Run it: Web server FrankenPHP, then tick Worker mode.").color(p.faint).size(10.5));
        }
        Some(server) => {
            let blocked = if matches!(server, "swoole" | "openswoole") { swoole.and_then(|s| s.clone().err()) } else { None };
            match blocked {
                Some(why) => {
                    ui.label(RichText::new(why).color(p.warning).size(10.5));
                }
                None => {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("Run it: a proxy site to `{}`, started as a site process.", octane::start_command(server, octane::PORT)))
                                .color(p.faint)
                                .size(10.5),
                        );
                        if ghost_button(ui, "Use octane:start", Icon::Link, p).clicked() {
                            form.proxy.on = true;
                            form.proxy.target = format!("127.0.0.1:{}", octane::PORT);
                            form.proxy.command = octane::start_command(server, octane::PORT);
                            form.proxy.run = true;
                        }
                    });
                }
            }
        }
        None => {}
    }
    if let Some((title, lines, done)) = task {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let status = match done {
                None => "running…",
                Some(true) => "done",
                Some(false) => "failed",
            };
            ui.label(RichText::new(format!("{title}: {status}")).color(if *done == Some(false) { p.danger } else { p.muted }).size(11.0));
            if done.is_some() && ghost_button(ui, "Close log", Icon::Close, p).clicked() {
                action = Some(OctaneAction::CloseLog);
            }
        });
        egui::ScrollArea::vertical().max_height(220.0).stick_to_bottom(true).id_salt("octane-log").show(ui, |ui| {
            let mut text = lines.join("\n");
            ui.add(egui::TextEdit::multiline(&mut text).font(egui::FontId::monospace(11.0)).desired_width(f32::INFINITY).interactive(false));
        });
    }
    action
}

fn vite_note(ui: &mut Ui, p: &Palette, host: &str) {
    let host = host.trim().to_ascii_lowercase();
    let host = if host.is_empty() { String::from("app.test") } else { host };
    let snippet = format!("server: {{ allowedHosts: ['{host}'] }},");
    ui.label(
        RichText::new("Vite answers 403 \"Blocked request\" to host names it does not know: add this to vite.config, or tick Rewrite Host header. Forwarding to 127.0.0.1 and seeing \"upstream down\"? Vite listens on [::1] only; start it with --host.")
            .color(p.warning)
            .size(10.5),
    );
    ui.horizontal(|ui| {
        let mut view = snippet.as_str();
        ui.add(egui::TextEdit::singleline(&mut view).font(egui::FontId::monospace(11.0)).desired_width(320.0));
        if ghost_button(ui, "Copy", Icon::Copy, p).clicked() {
            ui.ctx().copy_text(snippet.clone());
        }
    });
}

fn stack_badge(ui: &mut Ui, running: bool, p: &Palette) {
    if running {
        badge(ui, "Running", p.success_fill, p);
    } else {
        badge(ui, "Stopped", p.idle_fill, p);
    }
}


#[cfg(test)]
mod tests {
    use super::engines::validate_ports;
    use super::{default_host, set_port_line};

    #[test]
    fn ports_validation() {
        let php = vec![String::from("8.3.37")];
        let named = |http: u16, https: u16, mysql: u16| {
            vec![(String::from("Apache HTTP"), http), (String::from("Apache HTTPS"), https), (String::from("MySQL"), mysql)]
        };
        assert!(validate_ports(&named(8080, 8443, 3306), 9100, &php).is_ok());
        assert!(validate_ports(&named(8080, 8080, 3306), 9100, &php).unwrap_err().contains("8080"));
        assert!(validate_ports(&named(8080, 8443, 9931), 9100, &php).unwrap_err().contains("PHP 8.3.37"));
        assert!(validate_ports(&named(8080, 8443, 3306), 65000, &php).unwrap_err().contains("65535"));
        assert!(validate_ports(&named(0, 8443, 3306), 9100, &php).is_err());
    }

    /// A new error is toasted once; the same text never twice in a row.
    #[test]
    fn toast_feed() {
        let mut t = super::Toasts::default();
        t.watch(Some("port 80 busy"));
        assert_eq!(t.pending.take().as_deref(), Some("port 80 busy"));
        t.watch(Some("port 80 busy"));
        assert_eq!(t.pending.take(), None, "the error is still there, not new");
        t.watch(None);
        t.watch(Some("port 80 busy"));
        assert_eq!(t.pending.take(), None, "set again, but the last toast said the same");
        t.push(String::from("Laragon stopped"));
        t.watch(Some("MySQL failed"));
        assert_eq!(t.pending.take().as_deref(), Some("MySQL failed"), "the newest wins");
        t.watch(Some("port 80 busy"));
        assert_eq!(t.pending.take().as_deref(), Some("port 80 busy"), "after another toast it shows again");
    }

    #[test]
    fn cnf_port_rewrite() {
        let cnf = "[client]\nuser=glint_shutdown\nport=3306\n";
        assert_eq!(set_port_line(cnf, 3307), "[client]\nuser=glint_shutdown\nport=3307\n");
    }

    #[test]
    fn host_from_folder() {
        assert_eq!(default_host("D:/laragon/www/proyek-a"), "proyek-a.test");
        assert_eq!(default_host("D:/x/My App/public"), "my-app.test");
        assert_eq!(default_host("  "), "");
    }

    /// Installs Hurl if needed and runs the generated shims by full path.
    #[test]
    #[ignore]
    fn real_hurl_shims() {
        use super::*;
        let ctx = egui::Context::default();
        let mut env = EnvState::load(&Settings::default());
        if env.active(Kind::Hurl).is_none() {
            env.request_install(Kind::Hurl);
            while env.job.is_some() {
                env.tick(&ctx);
                std::thread::sleep(Duration::from_millis(200));
            }
            assert!(env.last_error.is_none(), "{:?}", env.last_error);
        }
        let hurl = env.active_exe(Kind::Hurl).expect("hurl.exe");
        println!("hurl.exe at {}", hurl.display());
        let shims = env.shim_dir();
        for (file, arg) in [("php.cmd", "-v"), ("composer.cmd", "-V"), ("hurl.cmd", "--version"), ("mysql.cmd", "--version")] {
            let out = Command::new("cmd").arg("/C").arg(shims.join(file)).arg(arg).output().unwrap();
            let text = String::from_utf8_lossy(&out.stdout);
            println!("{file} {arg}: {}", text.lines().next().unwrap_or(""));
            assert!(out.status.success(), "{file}");
        }
    }

    /// Launches glint's DBX (left running; close it afterwards) and checks the shared data dir.
    #[test]
    #[ignore]
    fn real_dbx_launch() {
        use super::*;
        let env = EnvState::load(&Settings::default());
        env.dbx_command().unwrap().spawn().unwrap();
        std::thread::sleep(Duration::from_secs(12));
        let db = env.paths.data(Kind::Dbx).join("dbx.db");
        println!("DBX data: {} exists={}", db.display(), db.is_file());
        assert!(db.is_file());
    }

    /// Real run through glint's own code paths into the default data root.
    /// `GLINT_REAL_HTTP`/`_HTTPS`/`_MYSQL` pick free ports; the site lives in %TEMP%.
    #[test]
    #[ignore]
    fn real_stack() {
        use super::*;
        let port = |k: &str, d: u16| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
        let mut settings = Settings::default();
        settings.apache_http = port("GLINT_REAL_HTTP", 8081);
        settings.apache_https = port("GLINT_REAL_HTTPS", 8444);
        settings.mysql_port = port("GLINT_REAL_MYSQL", 3306);
        let ctx = egui::Context::default();
        let mut env = EnvState::load(&settings);
        let wait = |env: &mut EnvState, what: &str, done: &dyn Fn(&EnvState) -> bool| {
            let deadline = std::time::Instant::now() + Duration::from_secs(1200);
            while !done(env) {
                assert!(std::time::Instant::now() < deadline, "timeout: {what}");
                env.tick(&ctx);
                std::thread::sleep(Duration::from_millis(200));
            }
        };
        for kind in [Kind::Php, Kind::Apache, Kind::Mysql, Kind::Composer, Kind::Mkcert, Kind::Dbx, Kind::Hurl] {
            if env.active(kind).is_none() {
                env.install_latest(kind).unwrap();
                wait(&mut env, kind.label(), &|e| e.job.is_none());
                assert!(env.last_error.is_none(), "{:?}", env.last_error);
            }
            println!("{} active: {:?}", kind.label(), env.active(kind));
        }

        let site_dir = std::env::temp_dir().join("glint-demo-site");
        fs::create_dir_all(&site_dir).unwrap();
        fs::write(
            site_dir.join("index.php"),
            "<?php echo 'glint ok PHP ', PHP_VERSION, ' pdo_mysql=', extension_loaded('pdo_mysql') ? 'yes' : 'no', \"\\n\";",
        )
        .unwrap();
        let php = env.active(Kind::Php).unwrap();
        env.sites.retain(|s| s.host != "glint-demo.test");
        env.sites.push(sites::Site {
            host: String::from("glint-demo.test"),
            root: site_dir.clone(),
            php: php.clone(),
            ssl: true,
            web: Web::Apache,
            proxy: None,
            worker: false,
        });
        sites::save(&env.sites_path(), &env.sites).unwrap();

        let mysql_ver = env.active(Kind::Mysql).unwrap();
        if env.svc_state(Kind::Mysql, &mysql_ver) == "needs setup" {
            env.sql_pw = String::from("glint-test-pw");
            env.begin_sql_setup(Kind::Mysql, mysql_ver.clone()).unwrap();
            assert!(env.sql_pw.is_empty(), "password must leave the UI field");
            wait(&mut env, "mysql setup", &|e| e.sql_job.is_none());
            assert!(env.last_error.is_none(), "{:?}", env.last_error);
        }
        env.start_stack().unwrap();
        assert!(env.sup.is_running("apache"));
        assert!(env.sup.is_running(&svc_key(Kind::Mysql, &mysql_ver)));
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        while !super::super::services::port_open(settings.mysql_port) {
            assert!(std::time::Instant::now() < deadline, "mysql port");
            std::thread::sleep(Duration::from_millis(250));
        }
        let run = |cmd: &mut Command| {
            let out = cmd.output().unwrap();
            format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
        };
        let http = settings.apache_http;
        let https = settings.apache_https;
        let body = run(Command::new("curl").args([
            "-s",
            "--resolve",
            &format!("glint-demo.test:{http}:127.0.0.1"),
            &format!("http://glint-demo.test:{http}/"),
        ]));
        println!("HTTP: {body}");
        assert!(body.contains("glint ok PHP"), "{body}");
        let ca = ssl::ca_root(&env.paths).join("rootCA.pem");
        // Schannel curl cannot check revocation for a private CA.
        let body = run(Command::new("curl").args([
            "-sS",
            "--ssl-no-revoke",
            "--cacert",
            &ca.to_string_lossy(),
            "--resolve",
            &format!("glint-demo.test:{https}:127.0.0.1"),
            &format!("https://glint-demo.test:{https}/"),
        ]));
        println!("HTTPS: {body}");
        assert!(body.contains("glint ok PHP"), "{body}");
        let bin = env.paths.app_dir(Kind::Mysql, &mysql_ver).join("bin");
        let out = run(Command::new(bin.join("mysql.exe"))
            .env("MYSQL_PWD", "glint-test-pw")
            .args(["--no-defaults", "-uroot", "-h127.0.0.1", "-e", "SELECT VERSION(), CURRENT_USER(), @@bind_address"])
            .arg(format!("-P{}", settings.mysql_port)));
        println!("MySQL: {out}");
        assert!(out.contains("root@localhost"), "{out}");

        let tools = env.tool_path(Some(&php));
        let path = platform::prepend_path(&std::env::var_os("PATH").unwrap_or_default(), &tools);
        let out = run(Command::new("cmd").env("PATH", &path).current_dir(&site_dir).args([
            "/C",
            "where php & php -v & composer -V & mysql --version",
        ]));
        println!("Terminal PATH check:\n{out}");
        assert!(out.contains(&format!("PHP {php}")), "{out}");

        env.stop_stack();
        let log = |env: &EnvState| {
            fs::read_to_string(env.paths.logs().join(format!("mysql-{mysql_ver}.log")))
                .unwrap_or_default()
                .matches("Shutdown complete")
                .count()
        };
        let after_stop = log(&env);
        println!("'Shutdown complete' lines after Stop stack: {after_stop}");
        assert!(after_stop >= 1);
        assert!(!env.stack_running());

        env.start_sql(Kind::Mysql, &mysql_ver).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        while !super::super::services::port_open(settings.mysql_port) {
            assert!(std::time::Instant::now() < deadline, "mysql port 2");
            std::thread::sleep(Duration::from_millis(250));
        }
        let paths = env.paths.clone();
        drop(env);
        let after_drop = fs::read_to_string(paths.logs().join(format!("mysql-{mysql_ver}.log")))
            .unwrap_or_default()
            .matches("Shutdown complete")
            .count();
        println!("'Shutdown complete' lines after dropping EnvState: {after_drop}");
        assert_eq!(after_drop, after_stop + 1);
    }

    /// Wave 2 for real, through glint's own code paths into the default data root: read each
    /// version index, install the chosen version, start, use, stop, read the log.
    /// `GLINT_W2_*` pick free ports; the demo site lives in %TEMP% and is removed from sites.tsv.
    #[test]
    #[ignore]
    fn real_wave2() {
        use super::*;
        use std::io::{Read, Write};
        let port = |k: &str, d: u16| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
        let mut settings = Settings::default();
        for (key, env_key, default) in [
            ("nginx_http", "GLINT_W2_HTTP", 18088),
            ("nginx_https", "GLINT_W2_HTTPS", 18448),
            ("mariadb_port", "GLINT_W2_MARIADB", 13307),
            ("redis_port", "GLINT_W2_REDIS", 16379),
            ("memcached_port", "GLINT_W2_MEMCACHED", 21211),
            ("mailpit_smtp", "GLINT_W2_SMTP", 11025),
            ("mailpit_ui", "GLINT_W2_MAILUI", 18025),
        ] {
            settings.set_port(key, port(env_key, default));
        }
        let only: Option<String> = std::env::var("GLINT_W2_ONLY").ok();
        let wanted = |kind: Kind| only.as_deref().map_or(true, |list| list.split(',').any(|s| s == kind.slug()));
        let ctx = egui::Context::default();
        let mut env = EnvState::load(&settings);
        assert!(env.index.values().all(|s| s.rx.is_none()) && env.job.is_none(), "load must not fetch or install");
        env.uses.insert("apache", false);
        let wait = |env: &mut EnvState, what: &str, done: &dyn Fn(&EnvState) -> bool| {
            let deadline = std::time::Instant::now() + Duration::from_secs(1500);
            while !done(env) {
                assert!(std::time::Instant::now() < deadline, "timeout: {what}");
                env.tick(&ctx);
                std::thread::sleep(Duration::from_millis(200));
            }
        };
        let run = |cmd: &mut Command| {
            let out = platform::run_hidden(cmd).output().unwrap();
            format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
        };
        let listening = |p: u16| {
            let out = Command::new("netstat").args(["-ano", "-p", "TCP"]).output().unwrap();
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .filter(|l| l.contains("LISTENING") && l.split_whitespace().nth(1).is_some_and(|a| a.ends_with(&format!(":{p}"))))
                .map(|l| l.split_whitespace().nth(1).unwrap_or("").to_string())
                .collect::<Vec<_>>()
                .join(" ")
        };
        let wait_port = |p: u16| {
            let deadline = std::time::Instant::now() + Duration::from_secs(60);
            while !super::super::services::port_open(p) {
                assert!(std::time::Instant::now() < deadline, "port {p} did not open");
                std::thread::sleep(Duration::from_millis(200));
            }
        };
        let tail = |env: &EnvState, name: &str, n: usize| {
            let text = fs::read_to_string(env.paths.logs().join(name)).unwrap_or_default();
            let lines: Vec<&str> = text.lines().collect();
            lines[lines.len().saturating_sub(n)..].join("\n")
        };

        for kind in [Kind::Nginx, Kind::Mariadb, Kind::Redis, Kind::Memcached, Kind::Mailpit, Kind::Node] {
            if !wanted(kind) {
                continue;
            }
            let engine = engines::get(kind);
            if !matches!(engine.source().map(|s| &s.index), Some(Index::None)) {
                env.ensure_index(kind, true);
                wait(&mut env, "index", &|e| e.index.get(&kind).is_some_and(|s| s.rx.is_none()));
                let state = env.index.get(&kind).unwrap();
                let list: Vec<&Release> = env.releases.iter().filter(|r| r.kind == kind).collect();
                println!(
                    "[{}] index: {} versions, error={:?}, cache={} bytes, newest: {}",
                    engine.label,
                    list.len(),
                    state.error,
                    fs::metadata(env.paths.cache(kind)).map(|m| m.len()).unwrap_or(0),
                    list.iter().take(4).map(|r| format!("{} {:?}", r.version, r.tags)).collect::<Vec<_>>().join(" | ")
                );
            }
            if env.active(kind).is_none() {
                let prefer = match kind {
                    Kind::Nginx => "stable",
                    Kind::Node | Kind::Mariadb => "LTS",
                    _ => "",
                };
                let rel = env
                    .releases
                    .iter()
                    .filter(|r| r.kind == kind)
                    .find(|r| prefer.is_empty() || r.tags.iter().any(|t| t.starts_with(prefer)))
                    .cloned()
                    .expect("a release");
                println!("[{}] installing {} from {} sha256={:?}", engine.label, rel.version, rel.url, rel.sha256);
                env.start_install(rel).unwrap();
                wait(&mut env, engine.label, &|e| e.job.is_none());
                assert!(env.last_error.is_none(), "{:?}", env.last_error);
            }
            let ver = env.active(kind).expect("installed");
            let exe = env.active_exe(kind).expect("main executable");
            println!("[{}] active {ver}: {}", engine.label, exe.display());
        }
        let shim = |env: &EnvState, name: &str, arg: &str| {
            let out = run(Command::new("cmd").arg("/C").arg(env.shim_dir().join(format!("{name}.cmd"))).arg(arg));
            let line = out.lines().find(|l| !l.trim().is_empty()).unwrap_or("").to_string();
            println!("shim {name} {arg}: {line}");
            line
        };

        if wanted(Kind::Node) {
            assert!(shim(&env, "node", "-v").starts_with('v'));
            for name in ["npm", "npx"] {
                assert!(shim(&env, name, "--version").chars().next().is_some_and(|c| c.is_ascii_digit()), "{name}");
            }
            let bundled = env.active_exe(Kind::Node).unwrap().with_file_name("corepack.cmd").is_file();
            println!("corepack bundled with this Node: {bundled}; shim written: {}", env.shim_dir().join("corepack.cmd").is_file());
            assert_eq!(bundled, env.shim_dir().join("corepack.cmd").is_file());
        }

        if wanted(Kind::Nginx) {
            let (http, https) = env.web_ports(Web::Nginx);
            let site_dir = std::env::temp_dir().join("glint nginx site");
            fs::create_dir_all(&site_dir).unwrap();
            fs::write(
                site_dir.join("index.php"),
                "<?php echo 'glint nginx ok PHP ', PHP_VERSION, ' uri=', $_SERVER['REQUEST_URI'], ' https=', $_SERVER['HTTPS'] ?? 'off', ' q=', $_GET['x'] ?? '', \"\\n\";",
            )
            .unwrap();
            fs::write(site_dir.join(".htaccess"), "Deny from all\n").unwrap();
            let php = env.active(Kind::Php).expect("PHP installed");
            let host = "glint-nginx.test";
            env.sites.retain(|s| s.host != host);
            env.sites.push(sites::Site { host: host.to_string(), root: site_dir.clone(), php: php.clone(), ssl: true, web: Web::Nginx, proxy: None, worker: false });
            env.start_web().unwrap();
            assert!(env.sup.is_running("nginx") && !env.sup.is_running("apache"));
            wait_port(http);
            println!("[Nginx] listening: {} {}", listening(http), listening(https));
            let mut check = env.nginx_command().unwrap();
            println!("[Nginx] nginx -t: {}", run(check.arg("-t")).trim().replace('\n', " | "));
            let body = run(Command::new("curl").args(["-s", "--resolve", &format!("{host}:{http}:127.0.0.1"), &format!("http://{host}:{http}/blog/post-1?x=42")]));
            println!("[Nginx] HTTP front controller: {}", body.trim());
            assert!(body.contains("glint nginx ok PHP") && body.contains("uri=/blog/post-1?x=42") && body.contains("q=42"), "{body}");
            let ca = ssl::ca_root(&env.paths).join("rootCA.pem");
            let body = run(Command::new("curl").args([
                "-sS",
                "--ssl-no-revoke",
                "--cacert",
                &ca.to_string_lossy(),
                "--resolve",
                &format!("{host}:{https}:127.0.0.1"),
                &format!("https://{host}:{https}/"),
            ]));
            println!("[Nginx] HTTPS (mkcert cert): {}", body.trim());
            assert!(body.contains("glint nginx ok PHP") && body.contains("https=on"), "{body}");
            let code = run(Command::new("curl").args(["-s", "-o", "NUL", "-w", "%{http_code}", "--resolve", &format!("{host}:{http}:127.0.0.1"), &format!("http://{host}:{http}/.htaccess")]));
            println!("[Nginx] GET /.htaccess -> {code}");
            assert_eq!(code.trim(), "403");
            let code = run(Command::new("curl").args(["-s", "-o", "NUL", "-w", "%{http_code}", &format!("http://127.0.0.1:{http}/")]));
            println!("[Nginx] unknown host -> {code}");
            assert!(shim(&env, "nginx", "-v").contains("nginx version"));
            let pid = nginx::pid_file(&env.paths);
            assert!(pid.is_file(), "nginx pid file");
            let started = std::time::Instant::now();
            env.stop_nginx();
            println!("[Nginx] nginx -s quit: stopped in {} ms, pid file left={}, port open={}", started.elapsed().as_millis(), pid.is_file(), super::super::services::port_open(http));
            assert!(!env.sup.is_running("nginx") && !pid.is_file() && !super::super::services::port_open(http));
            println!("[Nginx] access log: {}", tail(&env, &format!("{host}-nginx-access.log"), 2).replace('\n', " | "));
            env.stop_stack();
            env.sites.retain(|s| s.host != host);
        }

        if wanted(Kind::Mariadb) {
            let kind = Kind::Mariadb;
            let ver = env.active(kind).unwrap();
            let p = env.port("mariadb_port");
            if env.svc_state(kind, &ver) == "needs setup" {
                env.sql_pw = String::from("glint-test-pw");
                env.begin_sql_setup(kind, ver.clone()).unwrap();
                assert!(env.sql_pw.is_empty());
                wait(&mut env, "mariadb setup", &|e| e.sql_job.is_none());
                assert!(env.last_error.is_none(), "{:?}", env.last_error);
            } else {
                env.start_sql(kind, &ver).unwrap();
            }
            wait_port(p);
            println!("[MariaDB] listening: {}", listening(p));
            let client = env.active_exe(kind).unwrap();
            let out = run(Command::new(&client)
                .env("MYSQL_PWD", "glint-test-pw")
                .args(["--no-defaults", "-uroot", "-h127.0.0.1", "-N", "-e", "SELECT VERSION(), CURRENT_USER(), @@port, @@bind_address; SELECT COUNT(*) FROM mysql.user WHERE user='glint_shutdown'"])
                .arg(format!("-P{p}")));
            println!("[MariaDB] query: {}", out.trim().replace('\n', " | "));
            assert!(out.contains("root@localhost") && out.contains("127.0.0.1"), "{out}");
            let out = run(Command::new(&client).args(["--no-defaults", "-uroot", "-h127.0.0.1", "-e", "SELECT 1"]).arg(format!("-P{p}")));
            println!("[MariaDB] root without password: {}", out.trim().lines().next().unwrap_or(""));
            assert!(out.contains("Access denied"), "{out}");
            let cnf = fs::read_to_string(env.sql_cnf(kind, &ver)).unwrap();
            assert!(cnf.contains("user=glint_shutdown") && !cnf.contains("glint-test-pw"));
            assert!(shim(&env, "mariadb", "--version").to_lowercase().contains("mariadb"));
            let log = format!("mariadb-{ver}.log");
            // InnoDB logs "Shutdown completed" too; count the server's own final line.
            let count = |env: &EnvState| fs::read_to_string(env.paths.logs().join(&log)).unwrap_or_default().matches(": Shutdown complete
").count();
            let before = count(&env);
            env.stop_engine(kind, &ver);
            println!("[MariaDB] 'Shutdown complete' lines: {before} -> {}; last log line: {}", count(&env), tail(&env, &log, 1));
            assert_eq!(count(&env), before + 1);
            assert!(!super::super::services::port_open(p));
        }

        if wanted(Kind::Redis) {
            let kind = Kind::Redis;
            let ver = env.active(kind).unwrap();
            let p = env.port("redis_port");
            env.start_engine(kind, &ver).unwrap();
            wait_port(p);
            println!("[Redis] listening: {}", listening(p));
            let cli = engines::resolve(&env.paths.app_dir(kind, &ver), "redis-cli");
            let redis = |args: &[&str]| run(Command::new(&cli).args(["-h", "127.0.0.1", "-p", &p.to_string()]).args(args)).trim().replace('\n', " ");
            println!("[Redis] SET: {} GET: {} bind: {} dir: {}", redis(&["set", "glint", "ok"]), redis(&["get", "glint"]), redis(&["config", "get", "bind"]), redis(&["config", "get", "dir"]));
            assert_eq!(redis(&["get", "glint"]), "ok");
            assert!(shim(&env, "redis-cli", "--version").contains("redis-cli"));
            env.stop_engine(kind, &ver);
            assert!(!env.sup.is_running("redis") && !super::super::services::port_open(p));
            println!("[Redis] log after redis-cli shutdown: {}", tail(&env, "redis.log", 3).replace('\n', " | "));
            assert!(env.paths.data(kind).join("dump.rdb").is_file(), "dump.rdb saved on shutdown");
        }

        if wanted(Kind::Memcached) {
            let kind = Kind::Memcached;
            let ver = env.active(kind).unwrap();
            let p = env.port("memcached_port");
            env.start_engine(kind, &ver).unwrap();
            wait_port(p);
            println!("[Memcached] listening: {}", listening(p));
            let mut sock = std::net::TcpStream::connect(("127.0.0.1", p)).unwrap();
            sock.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            sock.write_all(b"set glint 0 0 2\r\nok\r\nget glint\r\nversion\r\n").unwrap();
            std::thread::sleep(Duration::from_millis(500));
            let mut buf = [0u8; 512];
            let n = sock.read(&mut buf).unwrap();
            let reply = String::from_utf8_lossy(&buf[..n]).replace("\r\n", " | ");
            println!("[Memcached] reply: {reply}");
            assert!(reply.contains("STORED") && reply.contains("VALUE glint 0 2"), "{reply}");
            drop(sock);
            env.stop_engine(kind, &ver);
            // The kill is immediate; Windows frees the listening socket a moment later.
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while super::super::services::port_open(p) && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(100));
            }
            assert!(!env.sup.is_running("memcached") && !super::super::services::port_open(p));
            println!("[Memcached] stopped");
        }

        if wanted(Kind::Mailpit) {
            let kind = Kind::Mailpit;
            let ver = env.active(kind).unwrap();
            let (smtp, web) = (env.port("mailpit_smtp"), env.port("mailpit_ui"));
            env.start_engine(kind, &ver).unwrap();
            wait_port(smtp);
            wait_port(web);
            println!("[Mailpit] listening: smtp {} ui {}; open button: {:?}", listening(smtp), listening(web), env.open_url(kind));
            let php = env.active(Kind::Php).unwrap();
            let ini = env.paths.app_dir(Kind::Php, &php).join("php.ini");
            let before = fs::read_to_string(&ini).unwrap();
            let had_bak = detail::bak_path(&ini).is_file();
            println!("[Mailpit] {}", env.apply_php_ini(kind).unwrap());
            let text = fs::read_to_string(&ini).unwrap();
            println!(
                "[Mailpit] php.ini: SMTP={:?} smtp_port={:?} sendmail_from={:?}",
                phpini::get_value(&text, "SMTP"),
                phpini::get_value(&text, "smtp_port"),
                phpini::get_value(&text, "sendmail_from")
            );
            let out = run(Command::new(engines::resolve(&env.paths.app_dir(Kind::Php, &php), "php")).arg("-c").arg(&ini).args([
                "-r",
                "var_dump(mail('dev@example.test', 'glint mailpit check', 'hello from php mail()'));",
            ]));
            println!("[Mailpit] php mail(): {}", out.trim());
            let api = run(Command::new("curl").args(["-s", &format!("http://127.0.0.1:{web}/api/v1/messages")]));
            let found = api.contains("glint mailpit check");
            println!("[Mailpit] API /api/v1/messages has the subject: {found}; total field: {}", api.split("\"total\":").nth(1).and_then(|s| s.split(',').next()).unwrap_or("?"));
            // The test's port is not the user's: put php.ini back exactly as it was.
            fs::write(&ini, before).unwrap();
            if !had_bak {
                let _ = fs::remove_file(detail::bak_path(&ini));
            }
            assert!(out.contains("bool(true)") && found, "{out} {api}");
            assert!(shim(&env, "mailpit", "version").to_lowercase().contains("mailpit"));
            env.stop_engine(kind, &ver);
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while super::super::services::port_open(smtp) && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(100));
            }
            assert!(!env.sup.is_running("mailpit") && !super::super::services::port_open(smtp));
            println!("[Mailpit] log: {}", tail(&env, "mailpit.log", 3).replace('\n', " | "));
        }

        assert!(!env.stack_running(), "everything stopped");
        println!("installed engines: {}", env.installed_count());
    }

    /// Reads every version index for real and prints what it offers (no installs).
    #[test]
    #[ignore]
    fn real_indexes() {
        use super::*;
        for engine in ENGINES {
            let pins = catalog::pinned(engine.kind).len();
            match catalog::fetch_index(engine.kind) {
                Ok(list) => {
                    let all = merged(catalog::pinned(engine.kind), list);
                    let mut series: Vec<String> = all.iter().map(|r| engine.series(&r.version)).collect();
                    series.dedup();
                    let with_sha = all.iter().filter(|r| r.sha256.is_some()).count();
                    println!(
                        "{:<12} {:>4} versions in {:>3} series, {with_sha} with sha256; newest {} {:?}; oldest {}; url {}",
                        engine.label,
                        all.len(),
                        series.len(),
                        all[0].version,
                        all[0].tags,
                        all[all.len() - 1].version,
                        all[0].url
                    );
                }
                Err(e) => println!("{:<12} {pins} pinned only: {e}", engine.label),
            }
        }
    }

    /// Installs the newest release of each tool-only engine into a temp root through
    /// `fetch::spawn_install`, runs it once, and deletes the root.
    #[test]
    #[ignore]
    fn real_installable() {
        use super::*;
        let root = std::env::temp_dir().join(format!("glint-installable-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let paths = EnvPaths::new(root.to_str().unwrap());
        let only: Option<String> = std::env::var("GLINT_W2_ONLY").ok();
        let checks: [(Kind, &[&str]); 7] = [
            (Kind::Python, &["--version"]),
            (Kind::Bun, &["--version"]),
            (Kind::Deno, &["--version"]),
            (Kind::Go, &["version"]),
            (Kind::Cloudflared, &["--version"]),
            (Kind::Caddy, &["version"]),
            (Kind::Adminer, &[]),
        ];
        let mut dests: Vec<(Kind, PathBuf)> = Vec::new();
        for (kind, args) in checks {
            if only.as_deref().is_some_and(|list| !list.split(',').any(|s| s == kind.slug())) {
                continue;
            }
            let engine = engines::get(kind);
            let live = catalog::fetch_index(kind).unwrap_or_default();
            let rel = merged(catalog::pinned(kind), live).into_iter().find(|r| r.tags.iter().any(|t| t == "latest")).expect("a release");
            let rx = fetch::spawn_install(rel.clone(), paths.clone());
            let mut done = None;
            while let Ok(msg) = rx.recv_timeout(Duration::from_secs(900)) {
                if let JobMsg::Done(result) = msg {
                    done = Some(result);
                    break;
                }
            }
            let dest = done.expect("install did not finish").unwrap_or_else(|e| panic!("{}: {e}", engine.label));
            let exe = engines::resolve(&dest, engine.exe);
            assert!(exe.is_file(), "{} layout: {}", engine.label, exe.display());
            let size = fs::metadata(paths.downloads().join(&rel.file)).map(|m| m.len()).unwrap_or(0);
            let said = if args.is_empty() {
                fs::read_to_string(&exe).unwrap_or_default().chars().take(40).collect::<String>().replace('\n', " ")
            } else {
                let out = platform::run_hidden(Command::new(&exe).args(args)).output().unwrap();
                format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)).lines().next().unwrap_or("").to_string()
            };
            println!("{:<12} {} ({} bytes, sha256 {:?}) from {} -> {}: {said}", engine.label, rel.version, size, rel.sha256.is_some(), rel.url, exe.strip_prefix(&root).unwrap_or(&exe).display());
            dests.push((kind, dest));
        }
        // The shims glint would write for these installs, run by full path.
        let active = |k: Kind| dests.iter().find(|(kind, _)| *kind == k).map(|(_, d)| d.clone());
        let mut targets = shims::targets(active, cfg!(windows));
        targets.retain(|t| t.argv.iter().all(|path| path.is_file()));
        shims::write(&root.join("bin"), &targets, None).unwrap();
        for (kind, args) in checks {
            let Some(shim) = engines::get(kind).shims.first().filter(|_| !args.is_empty() && active(kind).is_some()) else { continue };
            let file = root.join("bin").join(format!("{}.cmd", shim.name));
            let out = platform::run_hidden(Command::new("cmd").arg("/C").arg(&file).args(args)).output().unwrap();
            let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            println!("shim {} {}: {} | file: {}", shim.name, args.join(" "), text.lines().next().unwrap_or(""), fs::read_to_string(&file).unwrap_or_default().trim().replace("
", " ; "));
            assert!(out.status.success(), "{}", shim.name);
        }
        let _ = fs::remove_dir_all(root);
    }

    /// PostgreSQL for real in a throwaway data root: index, install, initdb, start, query,
    /// `pg_ctl stop`, log. `GLINT_W2_PG` picks the port.
    #[test]
    #[ignore]
    fn real_postgres() {
        use super::*;
        let root = std::env::temp_dir().join(format!("glint-pg-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let mut settings = Settings::default();
        settings.env_root = root.to_string_lossy().into_owned();
        let p: u16 = std::env::var("GLINT_W2_PG").ok().and_then(|v| v.parse().ok()).unwrap_or(15432);
        settings.set_port("postgres_port", p);
        let ctx = egui::Context::default();
        let mut env = EnvState::load(&settings);
        assert_eq!(env.installed_count(), 0, "a fresh root has nothing installed");
        let kind = Kind::Postgres;
        let wait = |env: &mut EnvState, what: &str, done: &dyn Fn(&EnvState) -> bool| {
            let deadline = std::time::Instant::now() + Duration::from_secs(1500);
            while !done(env) {
                assert!(std::time::Instant::now() < deadline, "timeout: {what}");
                env.tick(&ctx);
                std::thread::sleep(Duration::from_millis(200));
            }
        };
        env.ensure_index(kind, true);
        wait(&mut env, "index", &|e| e.index.get(&kind).is_some_and(|s| s.rx.is_none()));
        let rel = env.releases.iter().find(|r| r.kind == kind).cloned().unwrap();
        println!("[PostgreSQL] installing {} from {}", rel.version, rel.url);
        env.start_install(rel).unwrap();
        let mut seen = String::new();
        while env.job.is_some() {
            env.tick(&ctx);
            if let Some(job) = &env.job {
                if job.progress != seen && (job.progress.contains("0% of") || !job.progress.starts_with("downloading")) {
                    println!("[PostgreSQL] progress: {}", job.progress);
                }
                seen = job.progress.clone();
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        assert!(env.last_error.is_none(), "{:?}", env.last_error);
        let ver = env.active(kind).unwrap();
        assert_eq!(env.svc_state(kind, &ver), "stopped");
        let started = std::time::Instant::now();
        env.start_engine(kind, &ver).unwrap();
        println!("[PostgreSQL] initdb + start took {} ms", started.elapsed().as_millis());
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        while !super::super::services::port_open(p) {
            assert!(std::time::Instant::now() < deadline, "postgres port: {:?}", env.last_error);
            env.tick(&ctx);
            std::thread::sleep(Duration::from_millis(200));
        }
        let out = Command::new("netstat").args(["-ano", "-p", "TCP"]).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let bound: Vec<&str> = text.lines().filter(|l| l.contains("LISTENING") && l.contains(&format!(":{p} "))).filter_map(|l| l.split_whitespace().nth(1)).collect();
        println!("[PostgreSQL] listening: {bound:?}");
        assert_eq!(bound, [format!("127.0.0.1:{p}")]);
        let shim = env.shim_dir().join("psql.cmd");
        let mut query = None;
        // The port opens a moment before the server accepts sessions.
        for _ in 0..20 {
            let out = platform::run_hidden(Command::new("cmd").arg("/C").arg(&shim).args([
                "-U",
                "postgres",
                "-h",
                "127.0.0.1",
                "-p",
                &p.to_string(),
                "-At",
                "-c",
                "select version(), current_setting('listen_addresses'), current_user",
            ]))
            .output()
            .unwrap();
            if out.status.success() {
                query = Some(String::from_utf8_lossy(&out.stdout).trim().to_string());
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        println!("[PostgreSQL] psql shim: {query:?}");
        assert!(query.is_some_and(|q| q.contains("PostgreSQL") && q.contains("127.0.0.1")));
        env.stop_engine(kind, &ver);
        let log = fs::read_to_string(env.paths.logs().join("postgres.log")).unwrap_or_default();
        let lines: Vec<&str> = log.lines().collect();
        println!("[PostgreSQL] log tail: {}", lines[lines.len().saturating_sub(3)..].join(" | "));
        assert!(log.contains("database system is shut down") && !env.stack_running());
        drop(env);
        let _ = fs::remove_dir_all(root);
    }

    /// Lays out the Environment and Sites pages headlessly (no window) over a fixture root:
    /// catalogue, installed cards, picker, size confirmation, Nginx site form, detail view.
    #[test]
    #[ignore]
    fn real_pages_lay_out() {
        use super::*;
        let root = std::env::temp_dir().join(format!("glint-pages-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let mut settings = Settings::default();
        settings.env_root = root.to_string_lossy().into_owned();
        let ctx = egui::Context::default();
        super::super::theme::install_fonts(&ctx);
        super::super::theme::apply(&ctx, &settings);
        let p = Palette::from_settings(&settings);
        let frames = |env: &mut EnvState, settings: &mut Settings, sites: bool| {
            let mut texts = 0;
            for _ in 0..3 {
                let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        if sites {
                            env.show_sites(ui, &p);
                        } else {
                            env.show_environment(ui, &p, settings);
                        }
                    });
                });
                // No renderer here: the font atlas upload is dropped on purpose.
                out.textures_delta.clear();
                texts = out.shapes.len();
            }
            texts
        };

        let mut env = EnvState::load(&settings);
        let empty = frames(&mut env, &mut settings, false);
        println!("first run (nothing installed): {empty} shapes; installed={}", env.installed_count());
        assert_eq!(env.installed_count(), 0);
        assert!(env.index.is_empty() && env.job.is_none(), "nothing fetched or installed by showing the page");

        for dir in ["nginx-1.30.8", "apache-2.4.71", "mariadb-11.8.10", "redis-8.12.0", "mailpit-1.34.1", "jdk-21.0.13.1", "flutter-3.50.1", "dart-3.14.2", "php-8.4.1", "node-26.14.0"] {
            fs::create_dir_all(root.join("apps").join(dir)).unwrap();
        }
        env.refresh();
        let rel = Release::new(Kind::Flutter, "3.50.1", "https://storage.googleapis.com/x/flutter_windows_3.50.1-stable.zip");
        env.big = Some((rel, 1_869_410_092));
        env.picker = Some(Picker { kind: Kind::Node, filter: String::new(), typed: String::from("22.1.0") });
        let installed = frames(&mut env, &mut settings, false);
        println!("with 10 engines, picker and size prompt: {installed} shapes; notes for Flutter: {:?}", env.shim_notes(Kind::Flutter));
        assert!(installed > empty);
        assert!(env.index.is_empty(), "opening a picker by field does not fetch; only the Install… click does");
        assert_eq!(env.shim_notes(Kind::Flutter).len(), 1);

        env.picker = None;
        env.big = None;
        env.sites.push(sites::Site { host: String::from("shop.test"), root: root.clone(), php: String::from("8.4.1"), ssl: false, web: Web::Nginx, proxy: None, worker: false });
        env.begin_add_site();
        if let Some(form) = env.form.as_mut() {
            form.web = Web::Nginx;
        }
        println!("sites page with the Nginx form: {} shapes; site URL {}", frames(&mut env, &mut settings, true), env.site_http(&env.sites[env.sites.len() - 1]));
        assert!(env.site_http(&env.sites[env.sites.len() - 1]).ends_with(":8088"));
        // On port 80 the address has no port, as on Laragon.
        env.ports.insert("nginx_http", 80);
        let shop = env.sites.len() - 1;
        assert_eq!((env.site_http(&env.sites[shop]), env.site_url(&env.sites[shop])), (String::from("shop.test"), String::from("http://shop.test")));
        env.ports.insert("nginx_http", 8088);
        let hosts = vec![String::from("shop.test")];
        env.detail = Some(detail::Detail::new(Kind::Nginx, String::from("1.30.8"), &env.paths, &hosts));
        println!("detail view of Nginx: {} shapes", frames(&mut env, &mut settings, false));
        drop(env);
        let _ = fs::remove_dir_all(root);
    }
}
