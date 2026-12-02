//! `glint env <command>`: the stack from a terminal (and the MCP server built on it).
//!
//! GUI and CLI never share a supervisor; the pid files in `<root>/logs` are the one truth.
//! The CLI adopts every pid file (also while a window is open), starts services detached
//! with their own pid file, stops by pid and removes the pid file first, and never takes
//! `glint.lock`. The window re-adopts pid files and re-reads config.conf and sites.tsv every
//! two seconds (`sync_external`), and does not respawn a process whose pid file is gone.

use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use eframe::egui;
use serde_json::{json, Value};

use super::super::config::{self, Settings};
use super::engines::{self, Run, ENGINES};
use super::fetch::JobMsg;
use super::paths::Kind;
use super::procs::{svc_from_key, Svc};
use super::sites::{self, Web};
use super::{doctor, hosts, EnvState};

/// (name, usage, what it does). A command accepts exactly the options its usage names.
const COMMANDS: [(&str, &str, &str); 12] = [
    ("status", "status [--json]", "Installed engines, running services (pid, ports) and sites"),
    ("start", "start [<engine>]", "Start the stack, or one service"),
    ("stop", "stop [<engine>]", "Stop the stack, or one service"),
    ("restart", "restart [<engine>]", "Stop, then start the stack or one service"),
    ("use", "use <engine> <version>", "Make a version active and rewrite the shims"),
    ("list", "list [<engine>] [--available] [--json]", "Installed versions; --available: known releases"),
    ("install", "install <engine> <version|latest>", "Download and install a version (progress on stderr)"),
    ("sites", "sites [--json]", "The sites"),
    ("site add", "site add <folder> [--host h] [--php v] [--web apache|nginx|frankenphp] [--ssl]", "Add a site; the hosts file change asks for admin rights"),
    ("site rm", "site rm <host>", "Remove a site"),
    ("doctor", "doctor [--json]", "The Doctor checks"),
    ("mcp", "mcp", "MCP server (JSON-RPC on stdin/stdout) for AI agents such as Claude"),
];

#[derive(Debug, PartialEq)]
pub(super) enum Cmd {
    Help(Option<&'static str>),
    Status { json: bool },
    Start(Option<String>),
    Stop(Option<String>),
    Restart(Option<String>),
    Use(String, String),
    List { engine: Option<String>, available: bool, json: bool },
    Install(String, String),
    Sites { json: bool },
    SiteAdd { folder: String, host: Option<String>, php: Option<String>, web: Option<String>, ssl: bool },
    SiteRm(String),
    Doctor { json: bool },
    Mcp,
}

/// What a command produced: data (printed by the function, or as JSON when it is `None`) or
/// a message.
pub(super) enum Out {
    Data(Value, Option<fn(&Value)>),
    Text(String),
}

/// The arguments after `env`. Exit code: 0 ok, 1 error, 2 usage.
pub fn run(args: &[String]) -> u8 {
    if args.is_empty() {
        eprint!("{}", help(None));
        return 2;
    }
    if let Some(code) = super::project::run(args) {
        return code;
    }
    let cmd = match parse(args) {
        Ok(Cmd::Help(topic)) => {
            print!("{}", help(topic));
            return 0;
        }
        Ok(cmd) => cmd,
        Err(e) => {
            eprintln!("glint env: {e}\nTry 'glint env --help'.");
            return 2;
        }
    };
    private_std_handles();
    if cmd == Cmd::Mcp {
        return super::mcp::serve();
    }
    match with_env(|env, settings| exec(env, settings, cmd, &mut |line| eprintln!("{line}"))) {
        Ok(Out::Data(value, Some(text))) => {
            text(&value);
            0
        }
        Ok(Out::Data(value, None)) => {
            println!("{value}");
            0
        }
        Ok(Out::Text(text)) => {
            println!("{text}");
            0
        }
        Err(e) => {
            eprintln!("glint env: {e}");
            1
        }
    }
}

/// Runs `f` on the stack as it is on disk now.
pub(super) fn with_env<T>(f: impl FnOnce(&mut EnvState, &mut Settings) -> T) -> T {
    let (mut settings, warning) = Settings::load();
    if let Some(warning) = warning {
        eprintln!("glint env: {warning}");
    }
    let mut env = EnvState::load_as(&settings, false);
    let result = f(&mut env, &mut settings);
    // EnvState's Drop stops every service it tracks; services started here must outlive the
    // CLI. Only the version lists, the bulk of it, are freed: the MCP server loads one per call.
    drop(std::mem::take(&mut env.releases));
    std::mem::forget(env);
    result
}

fn help(topic: Option<&str>) -> String {
    let mut out = String::new();
    if topic.is_none() {
        out.push_str("Usage: glint env <command> [options]\nManage the glint stack without the window.\n\n");
    }
    for &(name, usage, about) in COMMANDS.iter().chain(&super::project::COMMANDS) {
        if topic.is_none_or(|t| name == t || name.starts_with(&format!("{t} "))) {
            out.push_str(&format!("  glint env {usage}\n      {about}\n"));
        }
    }
    if topic.is_none() {
        out.push_str(
            "\n<engine> is a slug such as php, mysql, redis or mailpit (see `glint env list`).\n\
             Exit codes: 0 ok, 1 error, 2 usage. To list a file named env: glint ./env\n",
        );
    }
    out
}

fn parse(args: &[String]) -> Result<Cmd, String> {
    let mut words = args.iter().map(String::as_str);
    let name: &'static str = match words.next().unwrap_or_default() {
        "-h" | "--help" | "help" => return Ok(Cmd::Help(None)),
        "site" => match words.next() {
            Some("add") => "site add",
            Some("rm") => "site rm",
            Some("-h" | "--help") => return Ok(Cmd::Help(Some("site"))),
            Some(other) => return Err(format!("unknown site command '{other}' (add or rm)")),
            None => return Err(String::from("site needs add or rm")),
        },
        word => COMMANDS
            .iter()
            .map(|c| c.0)
            .find(|c| *c == word && !c.contains(' '))
            .ok_or_else(|| format!("unknown command '{word}'"))?,
    };
    let usage = COMMANDS.iter().find(|c| c.0 == name).map_or("", |c| c.1);
    let (mut pos, mut flags) = (Vec::new(), Vec::new());
    let (mut host, mut php, mut web) = (None, None, None);
    while let Some(word) = words.next() {
        match word {
            "-h" | "--help" => return Ok(Cmd::Help(Some(name))),
            "--json" | "--available" | "--ssl" => flags.push(word),
            "--host" | "--php" | "--web" => {
                let value = words.next().filter(|v| !v.starts_with('-')).ok_or_else(|| format!("{word} needs a value"))?;
                flags.push(word);
                let slot = match word {
                    "--host" => &mut host,
                    "--php" => &mut php,
                    _ => &mut web,
                };
                *slot = Some(value.to_string());
            }
            _ if word.starts_with('-') && word.len() > 1 => return Err(format!("unknown option '{word}'")),
            _ => pos.push(word.to_string()),
        }
    }
    if let Some(flag) = flags.iter().find(|f| !usage.contains(**f)) {
        return Err(format!("{name} does not take {flag}"));
    }
    let (min, max) = match name {
        "start" | "stop" | "restart" | "list" => (0, 1),
        "use" | "install" => (2, 2),
        "site add" | "site rm" => (1, 1),
        _ => (0, 0),
    };
    if pos.len() < min || pos.len() > max {
        return Err(format!("usage: glint env {usage}"));
    }
    let json = flags.contains(&"--json");
    let mut pos = pos.into_iter();
    let mut next = || pos.next().unwrap_or_default();
    Ok(match name {
        "status" => Cmd::Status { json },
        "start" => Cmd::Start(Some(next()).filter(|e| !e.is_empty())),
        "stop" => Cmd::Stop(Some(next()).filter(|e| !e.is_empty())),
        "restart" => Cmd::Restart(Some(next()).filter(|e| !e.is_empty())),
        "use" => Cmd::Use(next(), next()),
        "list" => Cmd::List { engine: Some(next()).filter(|e| !e.is_empty()), available: flags.contains(&"--available"), json },
        "install" => Cmd::Install(next(), next()),
        "sites" => Cmd::Sites { json },
        "site add" => Cmd::SiteAdd { folder: next(), host, php, web, ssl: flags.contains(&"--ssl") },
        "site rm" => Cmd::SiteRm(next()),
        "mcp" => Cmd::Mcp,
        _ => Cmd::Doctor { json },
    })
}

/// An engine by slug or label, any case.
pub(super) fn kind_of(word: &str) -> Result<Kind, String> {
    ENGINES
        .iter()
        .find(|e| e.slug.eq_ignore_ascii_case(word) || e.label.eq_ignore_ascii_case(word))
        .map(|e| e.kind)
        .ok_or_else(|| format!("unknown engine '{word}' (see glint env list --available)"))
}

/// `progress` gets the steps of a long command (install).
pub(super) fn exec(env: &mut EnvState, settings: &mut Settings, cmd: Cmd, progress: &mut dyn FnMut(String)) -> Result<Out, String> {
    Ok(match cmd {
        Cmd::Help(_) | Cmd::Mcp => Out::Text(String::new()),
        Cmd::Status { json } => {
            let value = json!({
                "data_root": env.paths.root.display().to_string(),
                "gui_pid": env.instance.other,
                "engines": installed(env, None),
                "services": services(env),
                "sites": site_list(env),
            });
            show(json, value, print_status)
        }
        Cmd::Start(engine) => Out::Text(start(env, engine.as_deref())?),
        Cmd::Stop(engine) => Out::Text(stop(env, engine.as_deref())?),
        Cmd::Restart(engine) => {
            let stopped = stop(env, engine.as_deref())?;
            Out::Text(format!("{stopped}\n{}", start(env, engine.as_deref())?))
        }
        Cmd::Use(engine, ver) => {
            let kind = kind_of(&engine)?;
            let versions = env.versions(kind);
            if !versions.contains(&ver) {
                return Err(format!("{} {ver} is not installed (installed: {})", kind.label(), list_or_none(&versions)));
            }
            env.set_active(kind, ver.clone(), settings)?;
            Out::Text(format!("{} {ver} is active", kind.label()))
        }
        Cmd::List { engine, available, json } => {
            let only = engine.as_deref().map(kind_of).transpose()?;
            if available {
                show(json, Value::Array(releases(env, only)), print_releases)
            } else {
                show(json, Value::Array(installed(env, only)), print_installed)
            }
        }
        Cmd::Install(engine, ver) => Out::Text(install(env, kind_of(&engine)?, &ver, progress)?),
        Cmd::Sites { json } => show(json, Value::Array(site_list(env)), print_sites),
        Cmd::SiteAdd { folder, host, php, web, ssl } => {
            let web = web.map(|w| Web::ALL.into_iter().find(|x| x.slug() == w).ok_or(format!("unknown web server '{w}' (apache, nginx, frankenphp)"))).transpose()?;
            site_form(env, &folder, host, php, web, ssl)?;
            let (host, root) = save_site(env)?;
            Out::Text(format!("{host} -> {root}"))
        }
        Cmd::SiteRm(host) => {
            if let Some(error) = &env.sites_error {
                return Err(format!("{error} (fix or delete the file first)"));
            }
            let idx = env.sites.iter().position(|s| s.host == host).ok_or(format!("no site {host}"))?;
            env.sites.remove(idx);
            env.tunnels.retain(|t| t.host != host);
            env.commit_sites()?;
            Out::Text(format!("{host} removed"))
        }
        Cmd::Doctor { json } => {
            let checks: Vec<Value> = doctor::run(env.doctor_input())
                .into_iter()
                .map(|c| json!({"level": c.level.label(), "title": c.title, "detail": c.detail}))
                .collect();
            show(json, Value::Array(checks), print_doctor)
        }
    })
}

/// The site form filled as `site add` does; `save_site` saves it (`glint env up` sets more first).
pub(super) fn site_form(env: &mut EnvState, folder: &str, host: Option<String>, php: Option<String>, web: Option<Web>, ssl: bool) -> Result<(), String> {
    if let Some(php) = php.as_ref().filter(|v| !env.versions(Kind::Php).contains(v)) {
        return Err(format!("PHP {php} is not installed (installed: {})", list_or_none(&env.versions(Kind::Php))));
    }
    if ssl && !env.mkcert_ready() {
        eprintln!("glint env: mkcert is not installed; the site is added without HTTPS");
    }
    let folder = std::path::absolute(folder).map_err(|e| format!("{folder}: {e}"))?.display().to_string();
    env.begin_add_site();
    if let Some(form) = env.form.as_mut() {
        form.root = folder;
        form.fw.sync(&form.root);
        form.proxy.sync(&form.root, form.fw.detected, true);
        form.host = host.unwrap_or_else(|| super::default_host(&form.root));
        form.php = php.unwrap_or(std::mem::take(&mut form.php));
        form.web = web.unwrap_or(form.web);
        form.ssl = ssl;
    }
    Ok(())
}

/// Saves the open site form; (host, document root) of the saved site.
pub(super) fn save_site(env: &mut EnvState) -> Result<(String, String), String> {
    let host = env.form.as_ref().map(|f| f.host.trim().to_ascii_lowercase()).unwrap_or_default();
    env.save_form();
    if let Some(form) = env.form.take() {
        return Err(form.error.unwrap_or_else(|| String::from("the site was not saved")));
    }
    env.last_error.take().map_or(Ok(()), Err)?;
    let site = env.sites.iter().find(|s| s.host == host).ok_or("the site was not saved")?;
    Ok((site.host.clone(), site.root.display().to_string()))
}

fn list_or_none(list: &[String]) -> String {
    if list.is_empty() {
        String::from("none")
    } else {
        list.join(", ")
    }
}

fn show(json: bool, value: Value, text: fn(&Value)) -> Out {
    Out::Data(value, (!json).then_some(text))
}

fn start(env: &mut EnvState, engine: Option<&str>) -> Result<String, String> {
    let Some(engine) = engine else {
        env.start_stack()?;
        wait_init(env)?;
        return Ok(String::from("stack started"));
    };
    let kind = kind_of(engine)?;
    if matches!(engines::get(kind).run, Run::None) {
        return Err(format!("{} is not a service", kind.label()));
    }
    let ver = env.active(kind).ok_or(format!("{} is not installed", kind.label()))?;
    env.start_engine(kind, &ver)?;
    wait_init(env)?;
    Ok(format!("{} {ver} started", kind.label()))
}

/// A first start that initializes a data dir (PostgreSQL `initdb`) runs on a worker.
pub(super) fn wait_init(env: &mut EnvState) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(300);
    while env.init_job.is_some() {
        if Instant::now() > deadline {
            return Err(String::from("the first-run init did not finish within 5 minutes"));
        }
        std::thread::sleep(Duration::from_millis(100));
        env.poll_init_job();
    }
    env.last_error.take().map_or(Ok(()), Err)
}

fn stop(env: &mut EnvState, engine: Option<&str>) -> Result<String, String> {
    match engine {
        None => {
            env.stop_stack();
            Ok(String::from("stack stopped"))
        }
        Some(engine) => {
            let kind = kind_of(engine)?;
            env.stop_kind(kind);
            Ok(format!("{} stopped", kind.label()))
        }
    }
}

pub(super) fn install(env: &mut EnvState, kind: Kind, ver: &str, progress: &mut dyn FnMut(String)) -> Result<String, String> {
    let label = kind.label();
    // Newest first: `8.3` is the newest 8.3.x, as in glint.json and the version files.
    let pick = |env: &EnvState| {
        let exact = env.releases.iter().find(|r| r.kind == kind && r.version == ver);
        exact.or_else(|| env.releases.iter().find(|r| r.kind == kind && (ver == "latest" || r.version.starts_with(&format!("{ver}."))))).cloned()
    };
    let rel = match pick(env) {
        Some(rel) => rel,
        None => {
            refresh_index(env, kind);
            pick(env).ok_or(format!("no {label} release {ver} is known (see glint env list {} --available)", kind.slug()))?
        }
    };
    if env.versions(kind).contains(&rel.version) {
        return Ok(format!("{label} {} is already installed", rel.version));
    }
    env.start_install(rel.clone())?;
    let job = env.job.take().ok_or("the install did not start")?;
    let mut last = String::new();
    for msg in job.rx.iter() {
        match msg {
            JobMsg::Progress(step) if step != last => {
                progress(format!("{label} {}: {step}", rel.version));
                last = step;
            }
            JobMsg::Progress(_) => {}
            JobMsg::Done(result) => {
                result?;
                env.refresh();
                env.last_error.take().map_or(Ok(()), Err)?;
                return Ok(format!("{label} {} installed", rel.version));
            }
        }
    }
    Err(String::from("install thread stopped"))
}

/// Reads the version list from its source when the cache is older than a day.
fn refresh_index(env: &mut EnvState, kind: Kind) {
    env.ensure_index(kind, false);
    while env.poll_indexes() {
        std::thread::sleep(Duration::from_millis(100));
    }
    if let Some(error) = env.index.get(&kind).and_then(|s| s.error.as_ref()) {
        eprintln!("glint env: the {} version list could not be refreshed: {error}", kind.label());
    }
    if let Some(error) = env.last_error.take() {
        eprintln!("glint env: {error}");
    }
}

// ---- data ---------------------------------------------------------------------------------

fn installed(env: &EnvState, only: Option<Kind>) -> Vec<Value> {
    ENGINES
        .iter()
        .filter(|e| only.is_none_or(|k| k == e.kind))
        .filter_map(|e| {
            let versions = env.versions(e.kind);
            (only.is_some() || !versions.is_empty())
                .then(|| json!({"engine": e.slug, "label": e.label, "installed": versions, "active": env.active(e.kind)}))
        })
        .collect()
}

/// Known releases; one engine also refreshes its list from the source when it is stale.
fn releases(env: &mut EnvState, only: Option<Kind>) -> Vec<Value> {
    if let Some(kind) = only {
        refresh_index(env, kind);
    }
    env.releases
        .iter()
        .filter(|r| only.is_none_or(|k| k == r.kind))
        .map(|r| json!({"engine": r.kind.slug(), "version": r.version, "tags": r.tags, "installed": env.versions(r.kind).contains(&r.version)}))
        .collect()
}

fn services(env: &EnvState) -> Vec<Value> {
    env.sup
        .pids()
        .into_iter()
        .filter(|(key, _)| env.sup.is_running(key))
        .map(|(key, pid)| {
            let (engine, version, ports) = describe(env, &key);
            json!({"key": key, "engine": engine, "version": version, "pid": pid, "ports": ports})
        })
        .collect()
}

/// (engine slug, version, configured ports) of a supervisor key.
fn describe(env: &EnvState, key: &str) -> (Option<&'static str>, Option<String>, Vec<u16>) {
    if let Svc::PhpCgi { ver, i } = svc_from_key(key) {
        let port = env.php_ports(&ver).get(i as usize).copied();
        return (Some(Kind::Php.slug()), Some(ver), port.into_iter().collect());
    }
    let sql = |e: &&engines::Engine| matches!(e.run, Run::Sql(_)) && key.strip_prefix(e.slug).is_some_and(|r| r.starts_with('-'));
    let Some(engine) = ENGINES.iter().find(|e| e.slug == key).or_else(|| ENGINES.iter().find(sql)) else {
        return (None, None, Vec::new());
    };
    let ver = key.strip_prefix(engine.slug).and_then(|r| r.strip_prefix('-')).map(str::to_string).or_else(|| env.active(engine.kind));
    (Some(engine.slug), ver, engine.ports.iter().map(|p| env.port(p.key)).collect())
}

fn site_list(env: &EnvState) -> Vec<Value> {
    env.sites
        .iter()
        .map(|s| {
            json!({
                "host": s.host,
                "address": env.site_http(s),
                "root": s.root.display().to_string(),
                "php": s.php,
                "web": s.web.slug(),
                "ssl": s.ssl,
                "proxy": s.proxy.as_ref().map(|p| p.target.clone()),
            })
        })
        .collect()
}

// ---- text output --------------------------------------------------------------------------

fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::from("-"),
        Value::Array(items) => items.iter().map(text).collect::<Vec<_>>().join(", "),
        other => other.to_string(),
    }
}

fn print_installed(v: &Value) {
    for e in v.as_array().into_iter().flatten() {
        let active = e["active"].as_str();
        let versions: Vec<String> = e["installed"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|ver| if Some(ver) == active { format!("{ver} (active)") } else { ver.to_string() })
            .collect();
        println!("  {:<14} {}", text(&e["engine"]), list_or_none(&versions));
    }
}

fn print_releases(v: &Value) {
    for r in v.as_array().into_iter().flatten() {
        let mark = if r["installed"] == true { "  installed" } else { "" };
        println!("  {:<14} {:<16} {}{mark}", text(&r["engine"]), text(&r["version"]), text(&r["tags"]));
    }
}

fn print_sites(v: &Value) {
    for s in v.as_array().into_iter().flatten() {
        let tls = if s["ssl"] == true { " https" } else { "" };
        let via = match s["proxy"].as_str() {
            Some(target) => format!("proxy {target}"),
            None => format!("{} {}", text(&s["web"]), text(&s["php"])),
        };
        println!("  {:<24} {}  ({}{tls})", text(&s["host"]), text(&s["root"]), via.trim());
    }
}

fn print_status(v: &Value) {
    println!("data root  {}", text(&v["data_root"]));
    match v["gui_pid"].as_u64() {
        Some(pid) => println!("window     open (PID {pid})"),
        None => println!("window     not open"),
    }
    println!("engines");
    print_installed(&v["engines"]);
    println!("services");
    let services = v["services"].as_array().cloned().unwrap_or_default();
    if services.is_empty() {
        println!("  none running");
    }
    for s in &services {
        println!("  {:<14} {:<10} pid {:<8} ports {}", text(&s["key"]), text(&s["version"]), text(&s["pid"]), text(&s["ports"]));
    }
    println!("sites");
    print_sites(&v["sites"]);
}

fn print_doctor(v: &Value) {
    for c in v.as_array().into_iter().flatten() {
        println!("[{}] {}", text(&c["level"]), text(&c["title"]));
        if c["detail"].as_str().is_some_and(|d| !d.is_empty()) {
            println!("       {}", text(&c["detail"]));
        }
    }
}

// ---- process plumbing ---------------------------------------------------------------------

/// Windows children inherit every inheritable handle: without this a service started here
/// would hold the caller's stdout pipe open, and `$(glint env start)` would never return.
#[cfg(windows)]
pub(super) fn private_std_handles() {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetStdHandle(which: u32) -> isize;
        fn SetHandleInformation(handle: isize, mask: u32, flags: u32) -> i32;
    }
    const HANDLE_FLAG_INHERIT: u32 = 1;
    // STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE: (DWORD)-10, -11, -12.
    for which in [-10i32, -11, -12] {
        unsafe {
            let handle = GetStdHandle(which as u32);
            if handle != 0 && handle != -1 {
                SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0);
            }
        }
    }
}

/// Unix: the child's stdio is the log file, and std closes every other fd on exec.
#[cfg(not(windows))]
pub(super) fn private_std_handles() {}

// ---- the window's side --------------------------------------------------------------------

/// config.conf and sites.tsv modification times.
pub type Stamps = (Option<SystemTime>, Option<SystemTime>);

pub(super) fn stamps() -> Stamps {
    let modified = |path: PathBuf| std::fs::metadata(path).and_then(|m| m.modified()).ok();
    (modified(config::config_path()), modified(config::config_dir().join("sites.tsv")))
}

const SYNC_EVERY: Duration = Duration::from_secs(2);

impl EnvState {
    /// Picks up what `glint env` changed: adopts the services it started, re-reads the active
    /// versions and the sites.
    pub fn sync_external(&mut self, settings: &mut Settings, ctx: &egui::Context) {
        ctx.request_repaint_after(SYNC_EVERY);
        if self.ext_at.elapsed() < SYNC_EVERY {
            return;
        }
        self.ext_at = Instant::now();
        if self.instance.other.is_none() {
            self.sup.adopt(&self.paths.logs());
        }
        self.site_procs_sync();
        let (conf, sites_file) = stamps();
        if conf != self.ext_stamp.0 {
            self.ext_stamp.0 = conf;
            let (disk, _) = Settings::load();
            if disk.env_active != self.active {
                self.active = disk.env_active.clone();
                settings.env_active = disk.env_active;
                if let Err(e) = self.write_shims() {
                    self.last_error = Some(e);
                }
            }
        }
        // An open site form keeps its row index: the list is re-read once it closes.
        if sites_file != self.ext_stamp.1 && self.form.is_none() {
            self.ext_stamp.1 = sites_file;
            let (list, error) = sites::load(&self.sites_path());
            if list != self.sites || error != self.sites_error {
                self.sites = list;
                self.sites_error = error;
                let content = hosts::system_content().unwrap_or_default();
                self.applied_hosts = hosts::managed_hosts(&content);
                self.conflicts = hosts::foreign_conflicts(&content, &self.host_list());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(line: &str) -> Result<Cmd, String> {
        parse(&line.split_whitespace().map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn parses_commands() {
        assert_eq!(p("status"), Ok(Cmd::Status { json: false }));
        assert_eq!(p("status --json"), Ok(Cmd::Status { json: true }));
        assert_eq!(p("start"), Ok(Cmd::Start(None)));
        assert_eq!(p("stop redis"), Ok(Cmd::Stop(Some(String::from("redis")))));
        assert_eq!(p("restart mysql"), Ok(Cmd::Restart(Some(String::from("mysql")))));
        assert_eq!(p("use php 8.3.1"), Ok(Cmd::Use(String::from("php"), String::from("8.3.1"))));
        assert_eq!(p("list mailpit --available --json"), Ok(Cmd::List { engine: Some(String::from("mailpit")), available: true, json: true }));
        assert_eq!(p("install redis latest"), Ok(Cmd::Install(String::from("redis"), String::from("latest"))));
        assert_eq!(p("sites --json"), Ok(Cmd::Sites { json: true }));
        assert_eq!(
            p("site add ./app --host a.test --php 8.3 --web nginx --ssl"),
            Ok(Cmd::SiteAdd {
                folder: String::from("./app"),
                host: Some(String::from("a.test")),
                php: Some(String::from("8.3")),
                web: Some(String::from("nginx")),
                ssl: true
            })
        );
        assert_eq!(p("site rm a.test"), Ok(Cmd::SiteRm(String::from("a.test"))));
        assert_eq!(p("doctor --json"), Ok(Cmd::Doctor { json: true }));
        assert_eq!(p("mcp"), Ok(Cmd::Mcp));
        assert!(p("mcp --json").is_err() && p("mcp x").is_err());
    }

    #[test]
    fn help_and_usage_errors() {
        assert_eq!(p("--help"), Ok(Cmd::Help(None)));
        assert_eq!(p("help"), Ok(Cmd::Help(None)));
        assert_eq!(p("start --help"), Ok(Cmd::Help(Some("start"))));
        assert_eq!(p("site -h"), Ok(Cmd::Help(Some("site"))));
        assert!(help(Some("site")).contains("site add") && help(Some("site")).contains("site rm"));
        assert!(!help(Some("start")).contains("restart"));
        for bad in ["frob", "use php", "install redis", "status extra", "start --json", "stop -x", "site", "site mv x", "site add", "site add x --host", "sites --ssl", "list --host x"] {
            assert!(p(bad).is_err(), "{bad} should be a usage error");
        }
    }

    #[test]
    fn engines_by_slug_or_label() {
        assert_eq!(kind_of("php"), Ok(Kind::Php));
        assert_eq!(kind_of("MariaDB"), Ok(Kind::Mariadb));
        assert!(kind_of("nope").is_err());
    }

    /// Paths and hosts with quotes, backslashes and control characters stay valid JSON.
    #[test]
    fn json_escaping() {
        let odd = "C:\\sites\\\"quoted\" app\tx\u{1}é";
        let line = json!({"root": odd}).to_string();
        assert!(line.contains(r#"C:\\sites\\\"quoted\" app\tx\u0001é"#), "{line}");
        let back: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(back["root"], odd);
        assert_eq!(text(&json!(null)), "-");
        assert_eq!(text(&json!([1025, 8025])), "1025, 8025");
    }
}
