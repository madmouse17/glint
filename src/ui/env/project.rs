//! Per-project versions and `glint.json`.
//!
//! Version-aware shims run `glint env exec <name> -- args`: the version comes from the nearest
//! folder (cwd up to the filesystem root) that names one in `glint.json`, the engine's own file
//! (`.php-version`, `.node-version`, `.nvmrc`, `.python-version`), `.tool-versions` (asdf) or
//! Herd's `herd.yml`. A prefix picks the newest installed match (`8.3` -> 8.3.12); a version that
//! is not installed runs the default with one line on stderr. Rust is left to rustup.
//!
//! `glint.json` also describes the site: `glint env up` makes it so, `down` stops its site
//! processes, `init` (and the site list's Export) writes one.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Map, Value};

use super::super::config::Settings;
use super::catalog::{self, Release};
use super::engines::ENGINES;
use super::paths::{EnvPaths, Kind};
use super::siteprocs::{self, ProcDef};
use super::sites::{Site, Web};
use super::{cli, dbtools, fetch, framework, osprobe, shims, EnvState};

pub const FILE: &str = "glint.json";

/// (name, usage, what it does), listed by `glint env --help`.
pub const COMMANDS: [(&str, &str, &str); 4] = [
    ("up", "up [<folder>]", "Make the site, services, database and site processes glint.json asks for"),
    ("down", "down [<folder>]", "Stop the project's site processes (services stay up for other sites)"),
    ("init", "init [<folder>]", "Write glint.json from the folder's site, or from what the folder holds"),
    ("exec", "exec <command> -- [<args>]", "Run a shim command with the version the folder asks for"),
];

/// The version files a kind honours besides `glint.json`: its own, and its `.tool-versions` names.
fn sources(kind: Kind) -> Option<(&'static [&'static str], &'static [&'static str])> {
    Some(match kind {
        Kind::Php => (&[".php-version"], &["php"]),
        Kind::Node => (&[".node-version", ".nvmrc"], &["nodejs", "node"]),
        Kind::Python => (&[".python-version"], &["python"]),
        Kind::Go => (&[], &["golang", "go"]),
        Kind::Bun => (&[], &["bun"]),
        Kind::Deno => (&[], &["deno"]),
        Kind::Zig => (&[], &["zig"]),
        Kind::Pnpm => (&[], &["pnpm"]),
        _ => return None,
    })
}

/// Shims of these kinds go through `glint env exec` (Composer: for the PHP it runs on).
pub fn dir_aware(kind: Kind) -> bool {
    kind == Kind::Composer || sources(kind).is_some()
}

// ---- version files ------------------------------------------------------------------------

/// `v22.1.0` -> `22.1.0`; a `v` before anything but a digit stays.
fn clean(word: &str) -> String {
    let word = word.trim().trim_matches(['"', '\'']);
    match word.strip_prefix('v') {
        Some(rest) if rest.starts_with(|c: char| c.is_ascii_digit()) => rest.to_string(),
        _ => word.to_string(),
    }
}

/// The first word of the first line that is not empty or a `#` comment.
fn first_word(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#'))?;
    Some(clean(line.split_whitespace().next()?))
}

/// asdf: `nodejs 22.1.0 20.0.0  # comment`; the first version of the first matching tool.
fn tool_versions(text: &str, names: &[&str]) -> Option<String> {
    text.lines().find_map(|line| {
        let mut words = line.split('#').next()?.split_whitespace();
        let tool = words.next()?;
        names.contains(&tool).then(|| words.next().map(clean)).flatten()
    })
}

/// Herd's `herd.yml`: the top-level `php: '8.3'`.
fn herd_php(text: &str) -> Option<String> {
    let value = text.lines().find_map(|l| l.strip_prefix("php:"))?;
    let value = clean(value.split('#').next()?);
    (!value.is_empty()).then_some(value)
}

fn json_version(text: &str, kind: Kind) -> Option<String> {
    let value: Value = serde_json::from_str(text).ok()?;
    value.get(kind.slug())?.as_str().map(clean)
}

/// (file, version) of the first file in `dir` that names a version of `kind`.
fn in_dir(dir: &Path, kind: Kind) -> Option<(String, String)> {
    let (files, asdf) = sources(kind)?;
    let read = |name: &str| fs::read_to_string(dir.join(name)).ok();
    let found = |name: &str, version: Option<String>| version.filter(|v| !v.is_empty()).map(|v| (name.to_string(), v));
    if let Some(hit) = found(FILE, read(FILE).and_then(|t| json_version(&t, kind))) {
        return Some(hit);
    }
    for name in files {
        if let Some(hit) = found(name, read(name).and_then(|t| first_word(&t))) {
            return Some(hit);
        }
    }
    if let Some(hit) = found(".tool-versions", read(".tool-versions").and_then(|t| tool_versions(&t, asdf))) {
        return Some(hit);
    }
    if kind == Kind::Php {
        return found("herd.yml", read("herd.yml").and_then(|t| herd_php(&t)));
    }
    None
}

/// The version the nearest folder from `start` up asks for, with the file that asked.
pub fn wanted(start: &Path, kind: Kind) -> Option<(String, String)> {
    start.ancestors().find_map(|dir| in_dir(dir, kind))
}

/// The newest installed version (`installed` is sorted oldest first) that `want` names:
/// `8.3` -> newest 8.3.x, `lts/*` -> newest LTS, `lts/iron` -> newest Iron, `node` -> newest.
/// `lts(v)` is the LTS codename of `v` (lowercase, may be empty), `None` when not an LTS.
fn pick(installed: &[String], want: &str, lts: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let want = clean(want);
    let ok = |v: &str| match want.strip_prefix("lts/") {
        Some("*") => lts(v).is_some(),
        Some(name) => lts(v).is_some_and(|n| n.eq_ignore_ascii_case(name)),
        None => matches!(want.as_str(), "node" | "stable" | "latest") || v == want || v.starts_with(&format!("{want}.")),
    };
    installed.iter().rev().find(|v| ok(v)).cloned()
}

/// Known Node releases (built in and the cached index), for their `LTS <codename>` tags.
fn node_releases(paths: &EnvPaths, want: &str) -> Vec<Release> {
    if !want.starts_with("lts") {
        return Vec::new();
    }
    let cached = catalog::load_cache(&paths.cache(Kind::Node), Kind::Node).map(|c| c.1).unwrap_or_default();
    catalog::merged(catalog::builtin(), cached).into_iter().filter(|r| r.kind == Kind::Node).collect()
}

/// The LTS codename of a Node version from its tag; a version the index does not know counts
/// as LTS when its major is even (codename unknown).
fn lts_name(known: &[Release], ver: &str) -> Option<String> {
    match known.iter().find(|r| r.version == ver) {
        Some(r) => r.tags.iter().find_map(|t| t.strip_prefix("LTS").map(|n| n.trim().to_lowercase())),
        None => ver.split('.').next()?.parse::<u32>().ok().filter(|m| m % 2 == 0).map(|_| String::new()),
    }
}

/// The installed version `want` names, for `glint.json` and the version files alike.
fn pick_installed(paths: &EnvPaths, installed: &[String], want: &str) -> Option<String> {
    let known = node_releases(paths, want);
    pick(installed, want, &|v| lts_name(&known, v))
}

fn install_hint(kind: Kind, want: &str) -> String {
    if want.starts_with("lts") {
        format!("glint env list {} --available", kind.slug())
    } else {
        format!("glint env install {} {want}", kind.slug())
    }
}

/// The version of `kind` to run in `cwd`: what the folder asks for when installed, else the
/// default (config.conf's choice, or the newest) with a note on stderr.
fn version_for(paths: &EnvPaths, settings: &Settings, kind: Kind, cwd: &Path) -> Option<String> {
    let installed = fetch::installed(paths, kind);
    let default = settings.env_active.get(kind.slug()).filter(|v| installed.contains(v)).or(installed.last()).cloned();
    let Some((file, want)) = wanted(cwd, kind) else { return default };
    if let Some(ver) = pick_installed(paths, &installed, &want) {
        return Some(ver);
    }
    let using = default.as_deref().unwrap_or("nothing");
    eprintln!("glint: {file} wants {want}, not installed; using {using} ({})", install_hint(kind, &want));
    default
}

// ---- exec ---------------------------------------------------------------------------------

/// `glint env exec <shim> -- <args>`: resolve, then run with the caller's stdio and pass the
/// exit code back. Reads config.conf and a few small files; never loads the whole state.
pub fn exec(args: &[String]) -> u8 {
    let [name, sep, ..] = args else {
        eprintln!("usage: glint env exec <command> -- [<args>]");
        return 2;
    };
    if sep != "--" {
        eprintln!("usage: glint env exec <command> -- [<args>]");
        return 2;
    }
    // `glint env exec <name> --` are the first five; the rest stay as the OS gave them.
    let rest: Vec<OsString> = std::env::args_os().skip(5).collect();
    let (settings, _) = Settings::load();
    let paths = EnvPaths::new(&settings.env_root);
    let cwd = std::env::current_dir().unwrap_or_default();
    // The engines that declare this shim, and the kinds they run through (Composer: PHP).
    let mut dirs: Vec<(Kind, Option<PathBuf>)> = Vec::new();
    for engine in ENGINES.iter().filter(|e| e.shims.iter().any(|s| s.name == name)) {
        let via = engine.shims.iter().filter(|s| s.name == name).filter_map(|s| s.via);
        for kind in std::iter::once(engine.kind).chain(via) {
            if !dirs.iter().any(|(k, _)| *k == kind) {
                dirs.push((kind, version_for(&paths, &settings, kind, &cwd).map(|v| paths.app_dir(kind, &v))));
            }
        }
    }
    let active = |kind: Kind| dirs.iter().find(|(k, _)| *k == kind).and_then(|(_, d)| d.clone());
    let Some(target) = shims::targets(active, cfg!(windows)).into_iter().find(|t| t.name == name) else {
        eprintln!("glint: {name} is not installed (see glint env list)");
        return 127;
    };
    let mut cmd = Command::new(&target.argv[0]);
    cmd.args(&target.argv[1..]).args(&target.args).args(rest).envs(target.env);
    hand_over(cmd, name)
}

/// Unix: become the program, so signals, the tty and the exit status are its own.
#[cfg(unix)]
fn hand_over(mut cmd: Command, name: &str) -> u8 {
    use std::os::unix::process::CommandExt;
    let err = cmd.exec();
    eprintln!("glint: could not run {name}: {err}");
    127
}

/// Windows: Ctrl+C reaches every process on the console; glint ignores it and waits, so the
/// child decides and its exit code (also 0xC000013A) comes back unchanged.
#[cfg(windows)]
fn hand_over(mut cmd: Command, name: &str) -> u8 {
    extern "system" fn ignore(_event: u32) -> i32 {
        1
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn SetConsoleCtrlHandler(handler: Option<extern "system" fn(u32) -> i32>, add: i32) -> i32;
    }
    unsafe {
        SetConsoleCtrlHandler(Some(ignore), 1);
    }
    match cmd.status() {
        Ok(status) => std::process::exit(status.code().unwrap_or(1)),
        Err(e) => {
            eprintln!("glint: could not run {name}: {e}");
            127
        }
    }
}

// ---- glint.json ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Project {
    /// (engine slug, version or prefix): `php`, `node`, ...
    pub versions: Vec<(&'static str, String)>,
    pub web: Option<Web>,
    pub host: Option<String>,
    pub ssl: bool,
    /// The document root, relative to the project folder; else framework detection.
    pub root: Option<String>,
    /// (MySQL, MariaDB or PostgreSQL, database name).
    pub db: Option<(Kind, String)>,
    /// (command, starts with the stack).
    pub processes: Vec<(String, bool)>,
}

impl Project {
    pub fn parse(text: &str) -> Result<Self, String> {
        let value: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        let obj = value.as_object().ok_or("expected a JSON object")?;
        let text = |obj: &Map<String, Value>, key: &str| match obj.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.clone())),
            Some(_) => Err(format!("\"{key}\" must be a string")),
        };
        let mut p = Self::default();
        for engine in ENGINES {
            if let Some(ver) = text(obj, engine.slug)? {
                p.versions.push((engine.slug, ver));
            }
        }
        p.web = text(obj, "web")?
            .map(|w| Web::ALL.into_iter().find(|x| x.slug() == w).ok_or(format!("unknown web server \"{w}\" (apache, nginx, frankenphp)")))
            .transpose()?;
        p.host = text(obj, "host")?;
        p.ssl = match obj.get("ssl") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => return Err(String::from("\"ssl\" must be true or false")),
        };
        p.root = text(obj, "root")?;
        p.db = match obj.get("db") {
            None | Some(Value::Null) => None,
            Some(Value::Object(db)) => {
                let engine = text(db, "engine")?.ok_or("\"db\" needs \"engine\" (mysql, mariadb, postgres)")?;
                let kind = ENGINES
                    .iter()
                    .find(|e| e.slug == engine && dbtools::has_tools(e.kind))
                    .ok_or(format!("unknown db engine \"{engine}\" (mysql, mariadb, postgres)"))?
                    .kind;
                let name = text(db, "name")?.ok_or("\"db\" needs \"name\"")?;
                dbtools::valid_db(&name)?;
                Some((kind, name))
            }
            Some(_) => return Err(String::from("\"db\" must be {\"engine\": ..., \"name\": ...}")),
        };
        let items = match obj.get("processes") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(items)) => items.clone(),
            Some(_) => return Err(String::from("\"processes\" must be a list")),
        };
        for item in items {
            p.processes.push(match item {
                Value::String(command) => (command, true),
                Value::Object(o) => {
                    let command = text(&o, "command")?.ok_or("a process needs \"command\"")?;
                    (command, o.get("with_site").and_then(Value::as_bool).unwrap_or(true))
                }
                _ => return Err(String::from("a process is a command or {\"command\": ..., \"with_site\": ...}")),
            });
        }
        Ok(p)
    }

    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        for (slug, ver) in &self.versions {
            m.insert(slug.to_string(), json!(ver));
        }
        if let Some(web) = self.web {
            m.insert(String::from("web"), json!(web.slug()));
        }
        if let Some(host) = &self.host {
            m.insert(String::from("host"), json!(host));
        }
        m.insert(String::from("ssl"), json!(self.ssl));
        if let Some(root) = &self.root {
            m.insert(String::from("root"), json!(root));
        }
        if let Some((kind, name)) = &self.db {
            m.insert(String::from("db"), json!({"engine": kind.slug(), "name": name}));
        }
        if !self.processes.is_empty() {
            let list = self.processes.iter().map(|(c, with)| if *with { json!(c) } else { json!({"command": c, "with_site": false}) });
            m.insert(String::from("processes"), Value::Array(list.collect()));
        }
        Value::Object(m)
    }
}

/// `8.4.15` -> `8.4`: a project names the series, any patch release serves it.
fn series(ver: &str) -> String {
    ver.split('.').take(2).collect::<Vec<_>>().join(".")
}

/// What a site is, as `glint.json`.
fn from_site(env: &EnvState, site: &Site) -> Project {
    let dir = framework::project_dir(&site.root);
    let root = (site.proxy.is_none() && site.root != framework::docroot(&dir))
        .then(|| site.root.strip_prefix(&dir).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_else(|_| site.root.display().to_string()));
    Project {
        versions: (!site.php.is_empty()).then(|| ("php", series(&site.php))).into_iter().collect(),
        web: Some(site.web),
        host: Some(site.host.clone()),
        ssl: site.ssl,
        root,
        db: None,
        processes: env.site_procs.defs.iter().filter(|d| d.host == site.host).map(|d| (d.command.clone(), d.with_site)).collect(),
    }
}

/// Writes `glint.json` in `dir`; keys already there that `p` does not set (`db`) are kept.
fn write(dir: &Path, p: &Project) -> Result<PathBuf, String> {
    let path = dir.join(FILE);
    let mut obj = match fs::read_to_string(&path) {
        Ok(text) => match serde_json::from_str::<Value>(&text) {
            Ok(Value::Object(obj)) => obj,
            _ => return Err(format!("{} is not a JSON object; fix or delete it first", path.display())),
        },
        Err(_) => Map::new(),
    };
    if let Value::Object(new) = p.to_json() {
        obj.extend(new);
    }
    let text = serde_json::to_string_pretty(&Value::Object(obj)).map_err(|e| e.to_string())? + "\n";
    fs::write(&path, text).map_err(|e| format!("Could not write {}: {e}", path.display()))?;
    Ok(path)
}

/// The site list's "Export glint.json".
pub(super) fn export(env: &EnvState, idx: usize) -> Result<PathBuf, String> {
    let site = env.sites.get(idx).ok_or("no such site")?;
    let dir = framework::project_dir(&site.root);
    if dir.as_os_str().is_empty() {
        return Err(format!("{} has no project folder", site.host));
    }
    write(&dir, &from_site(env, site))
}

fn site_of<'a>(env: &'a EnvState, dir: &Path) -> Option<&'a Site> {
    env.sites.iter().find(|s| framework::project_dir(&s.root) == dir)
}

fn init(env: &EnvState, dir: &Path) -> Result<PathBuf, String> {
    let p = match site_of(env, dir) {
        Some(site) => from_site(env, site),
        None => Project {
            versions: env.active(Kind::Php).map(|v| ("php", series(&v))).into_iter().collect(),
            web: Some(env.default_web()),
            host: Some(super::default_host(&dir.display().to_string())).filter(|h| !h.is_empty()),
            ..Project::default()
        },
    };
    write(dir, &p)
}

fn load(dir: &Path) -> Result<Project, String> {
    let path = dir.join(FILE);
    let text = fs::read_to_string(&path).map_err(|e| format!("Could not read {}: {e} (glint env init writes one)", path.display()))?;
    Project::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// The live pid of a site process from its pid file.
fn pid_of(env: &EnvState, def: &ProcDef) -> Option<u32> {
    siteprocs::live_pid(&siteprocs::pid_dir(&env.paths), &def.key())
}

/// Creates `name` unless it exists; starts the server first when it is not running.
fn ensure_db(env: &mut EnvState, kind: Kind, name: &str) -> Result<(), String> {
    let ver = env.active(kind).ok_or(format!("{} is not installed", kind.label()))?;
    if !env.version_running(kind, &ver) {
        env.start_engine(kind, &ver)?;
        cli::wait_init(env)?;
    }
    // glint's MySQL root has no password until one is set; then it comes from MYSQL_PWD.
    let key = super::svc::svc_key(kind, &ver);
    env.dbtools.pws.entry(key).or_insert_with(|| std::env::var("MYSQL_PWD").unwrap_or_default());
    let conn = env.db_conn(kind, &ver).ok_or(format!("{} has no client", kind.label()))?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let list = loop {
        match dbtools::list(&conn) {
            Ok(list) => break list,
            Err(_) if std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(500)),
            Err(e) => return Err(format!("{} {ver}: {e}", kind.label())),
        }
    };
    if !list.iter().any(|(db, _)| db == name) {
        conn.sql(None, &conn.create_sql(name, None))?;
    }
    Ok(())
}

/// `glint env up`: nothing is installed here; what is missing is listed and nothing changes.
fn up(env: &mut EnvState, dir: &Path) -> Result<String, String> {
    let p = load(dir)?;
    let mut missing = Vec::new();
    let mut php = None;
    for (slug, want) in &p.versions {
        let Some(kind) = ENGINES.iter().find(|e| e.slug == *slug).map(|e| e.kind) else { continue };
        match pick_installed(&env.paths, &env.versions(kind), want) {
            Some(ver) if kind == Kind::Php => php = Some(ver),
            Some(_) => {}
            None => missing.push(install_hint(kind, want)),
        }
    }
    for kind in p.web.map(Web::kind).into_iter().chain(p.db.as_ref().map(|d| d.0)) {
        if !env.is_installed(kind) {
            missing.push(format!("glint env install {} latest", kind.slug()));
        }
    }
    if !missing.is_empty() {
        return Err(format!("not installed (nothing was changed):\n  {}", missing.join("\n  ")));
    }

    let host = p.host.clone().unwrap_or_else(|| super::default_host(&dir.display().to_string()));
    let idx = env.sites.iter().position(|s| s.host == host);
    let web = p.web.or(idx.map(|i| env.sites[i].web)).unwrap_or_else(|| env.default_web());
    let php = php.or_else(|| idx.map(|i| env.sites[i].php.clone()).filter(|v| !v.is_empty())).or_else(|| env.active(Kind::Php));
    let root = p.root.as_ref().map(|r| dir.join(r));
    let want_root = root.clone().unwrap_or_else(|| framework::docroot(dir));
    let ssl = p.ssl && env.mkcert_ready();
    let same = idx.map(|i| &env.sites[i]).is_some_and(|s| {
        let root_ok = if s.proxy.is_some() { s.root == dir } else { s.root == want_root };
        let php_ok = s.proxy.is_some() || web == Web::Frankenphp || Some(&s.php) == php.as_ref();
        root_ok && php_ok && s.web == web && s.ssl == ssl
    });
    if !same {
        cli::site_form(env, &dir.display().to_string(), Some(host.clone()), php, Some(web), p.ssl)?;
        let worker = idx.is_some_and(|i| env.sites[i].worker);
        if let Some(form) = env.form.as_mut() {
            if let Some(root) = &root {
                form.fw.docroot = root.display().to_string();
            }
            form.index = idx;
            form.worker = worker;
        }
        cli::save_site(env)?;
    }
    env.start_web()?;
    if let Some((kind, name)) = &p.db {
        ensure_db(env, *kind, name)?;
    }
    let defs: Vec<ProcDef> = p.processes.iter().map(|(command, with_site)| ProcDef { host: host.clone(), command: command.clone(), with_site: *with_site }).collect();
    let new: Vec<ProcDef> = defs.iter().filter(|d| !env.site_procs.defs.iter().any(|x| x.key() == d.key())).cloned().collect();
    if !new.is_empty() {
        env.site_procs.defs.extend(new);
        siteprocs::save(&siteprocs::file_path(), &env.site_procs.defs)?;
    }
    for def in &defs {
        if pid_of(env, def).is_none() {
            env.site_proc_spawn(def)?;
        }
    }
    let url = env.hurl_sites().into_iter().find(|s| s.0 == host).map(|s| s.2).unwrap_or_default();
    Ok(format!("{host} is up: {url}"))
}

/// `glint env down`: the project's site processes; the services stay for the other sites.
fn down(env: &EnvState, dir: &Path) -> Result<String, String> {
    let host = match load(dir) {
        Ok(Project { host: Some(host), .. }) => host,
        _ => site_of(env, dir).map(|s| s.host.clone()).unwrap_or_else(|| super::default_host(&dir.display().to_string())),
    };
    let mut stopped = 0;
    for def in env.site_procs.defs.iter().filter(|d| d.host == host) {
        // The pid file goes first: an open glint window then sees a stop, not a crash to restart.
        let pid = pid_of(env, def);
        let _ = fs::remove_file(siteprocs::pid_dir(&env.paths).join(format!("{}.pid", def.key())));
        if let Some(pid) = pid {
            osprobe::kill_tree(pid);
            stopped += 1;
        }
    }
    Ok(format!("{host}: {stopped} site process(es) stopped"))
}

/// `up`, `down`, `init` and `exec`; `None` for every other command.
pub fn run(args: &[String]) -> Option<u8> {
    let (cmd, rest) = args.split_first()?;
    if cmd == "exec" {
        return Some(exec(rest));
    }
    let usage = COMMANDS.iter().find(|c| c.0 == cmd)?.1;
    if rest.iter().any(|a| a == "-h" || a == "--help") {
        println!("  glint env {usage}");
        return Some(0);
    }
    if rest.len() > 1 || rest.iter().any(|a| a.starts_with('-')) {
        eprintln!("glint env: usage: glint env {usage}");
        return Some(2);
    }
    let folder = rest.first().map_or(".", String::as_str);
    let dir = match std::path::absolute(folder) {
        Ok(dir) if dir.is_dir() => dir,
        _ => {
            eprintln!("glint env: {folder} is not a folder");
            return Some(1);
        }
    };
    cli::private_std_handles();
    let (settings, warning) = Settings::load();
    if let Some(warning) = warning {
        eprintln!("glint env: {warning}");
    }
    let mut env = EnvState::load_as(&settings, false);
    let result = match cmd.as_str() {
        "up" => up(&mut env, &dir),
        "down" => down(&env, &dir),
        _ => init(&env, &dir).map(|path| format!("wrote {}", path.display())),
    };
    // As in `cli::run`: services and site processes started here outlive the CLI.
    std::mem::forget(env);
    match result {
        Ok(line) => {
            println!("{line}");
            Some(0)
        }
        Err(e) => {
            eprintln!("glint env: {e}");
            Some(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_files() {
        for (text, want) in [("v22.1.0\n", "22.1.0"), ("lts/*", "lts/*"), ("# pinned\n\n  20  \n", "20"), ("lts/iron\r\n", "lts/iron"), ("node", "node")] {
            assert_eq!(first_word(text).as_deref(), Some(want), "{text:?}");
        }
        assert_eq!(first_word("\n# only a comment\n"), None);
        assert_eq!(first_word("3.12.1\n3.11\n").as_deref(), Some("3.12.1"), ".python-version: the first line");
        let asdf = "# tools\nphp 8.3.12\nnodejs 22.1.0 20.0.0 # two\ngolang 1.23.4\n";
        assert_eq!(tool_versions(asdf, &["php"]).as_deref(), Some("8.3.12"));
        assert_eq!(tool_versions(asdf, &["nodejs", "node"]).as_deref(), Some("22.1.0"));
        assert_eq!(tool_versions(asdf, &["golang", "go"]).as_deref(), Some("1.23.4"));
        assert_eq!(tool_versions(asdf, &["python"]), None);
        assert_eq!(tool_versions("tools php\nphp\n", &["php"]), None, "no version, no match");
        assert_eq!(herd_php("name: blog\nphp: '8.3'\nsecured: true\n").as_deref(), Some("8.3"));
        assert_eq!(herd_php("php: \"8.2\" # pinned\n").as_deref(), Some("8.2"));
        assert_eq!(herd_php("services:\n  php: 8.1\n"), None, "only the top-level key");
        assert_eq!(json_version(r#"{"php": "8.4", "node": "v22"}"#, Kind::Node).as_deref(), Some("22"));
        assert_eq!(json_version("not json", Kind::Php), None);
    }

    #[test]
    fn prefix_matching() {
        let installed: Vec<String> = ["8.2.1", "8.3.9", "8.3.12", "8.4.15"].map(String::from).to_vec();
        let none = |_: &str| None;
        assert_eq!(pick(&installed, "8.3", &none).as_deref(), Some("8.3.12"));
        assert_eq!(pick(&installed, "8.3.9", &none).as_deref(), Some("8.3.9"));
        assert_eq!(pick(&installed, "8", &none).as_deref(), Some("8.4.15"));
        assert_eq!(pick(&installed, "8.1", &none), None);
        assert_eq!(pick(&installed, "8.3.1", &none), None, "8.3.1 is not a prefix of 8.3.12");
        let node: Vec<String> = ["20.18.0", "22.11.0", "23.1.0", "24.2.0"].map(String::from).to_vec();
        let known = vec![
            Release { tags: vec![String::from("LTS Iron")], ..Release::new(Kind::Node, "20.18.0", "") },
            Release { tags: vec![String::from("LTS Jod")], ..Release::new(Kind::Node, "22.11.0", "") },
            Release::new(Kind::Node, "23.1.0", ""),
        ];
        let lts = |v: &str| lts_name(&known, v);
        assert_eq!(pick(&node, "lts/*", &lts).as_deref(), Some("24.2.0"), "unknown to the index, even major");
        assert_eq!(pick(&node, "lts/iron", &lts).as_deref(), Some("20.18.0"));
        assert_eq!(pick(&node, "lts/Jod", &lts).as_deref(), Some("22.11.0"));
        assert_eq!(pick(&node, "lts/hydrogen", &lts), None);
        assert_eq!(pick(&node, "v23", &lts).as_deref(), Some("23.1.0"));
        assert_eq!(pick(&node, "node", &lts).as_deref(), Some("24.2.0"));
        assert_eq!(pick(&node[..3], "lts/*", &|v| lts_name(&known[..2], v)).as_deref(), Some("22.11.0"), "odd majors are never LTS");
    }

    #[test]
    fn directory_walk() {
        let base = std::env::temp_dir().join(format!("glint-walk-{}", std::process::id()));
        let deep = base.join("a").join("b").join("c");
        fs::create_dir_all(&deep).unwrap();
        fs::write(base.join(".tool-versions"), "php 8.1.2\nnodejs 20.1.0\n").unwrap();
        fs::write(base.join("a").join(".php-version"), "8.2\n").unwrap();
        fs::write(base.join("a").join("herd.yml"), "php: '7.4'\n").unwrap();
        fs::write(base.join("a").join("b").join(FILE), r#"{"php": "8.4"}"#).unwrap();
        fs::write(base.join("a").join("b").join(".nvmrc"), "lts/*\n").unwrap();
        let hit = |dir: &Path, kind| wanted(dir, kind).map(|(f, v)| format!("{f} {v}"));
        assert_eq!(hit(&deep, Kind::Php).as_deref(), Some("glint.json 8.4"), "nearest folder wins");
        assert_eq!(hit(&base.join("a"), Kind::Php).as_deref(), Some(".php-version 8.2"), "own file before herd.yml");
        assert_eq!(hit(&base, Kind::Php).as_deref(), Some(".tool-versions 8.1.2"));
        assert_eq!(hit(&deep, Kind::Node).as_deref(), Some(".nvmrc lts/*"), "glint.json without node: the next file");
        assert_eq!(hit(&base.join("a"), Kind::Node).as_deref(), Some(".tool-versions 20.1.0"));
        assert_eq!(hit(&deep, Kind::Mysql), None, "not version-aware");
        assert!(dir_aware(Kind::Composer) && dir_aware(Kind::Zig) && !dir_aware(Kind::Rust) && !dir_aware(Kind::Mailpit));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn glint_json_round_trip() {
        let p = Project {
            versions: vec![("php", String::from("8.4")), ("node", String::from("lts/*"))],
            web: Some(Web::Frankenphp),
            host: Some(String::from("blog.test")),
            ssl: true,
            root: Some(String::from("public")),
            db: Some((Kind::Mysql, String::from("blog"))),
            processes: vec![(String::from("php artisan queue:work"), true), (String::from("npm run dev"), false)],
        };
        let text = serde_json::to_string_pretty(&p.to_json()).unwrap();
        let mut back = Project::parse(&text).unwrap();
        back.versions.sort();
        let mut want = p.clone();
        want.versions.sort();
        assert_eq!(back, want, "{text}");
        assert_eq!(Project::parse("{}").unwrap(), Project::default());
        assert_eq!(Project::parse(r#"{"processes": [{"command": "x"}]}"#).unwrap().processes, vec![(String::from("x"), true)]);
        for bad in ["[]", r#"{"php": 8.4}"#, r#"{"web": "iis"}"#, r#"{"ssl": "yes"}"#, r#"{"db": {"engine": "redis", "name": "x"}}"#, r#"{"db": {"engine": "mysql", "name": "a b"}}"#, r#"{"processes": "x"}"#, "{"] {
            assert!(Project::parse(bad).is_err(), "{bad}");
        }
        // Export keeps keys it does not write.
        let dir = std::env::temp_dir().join(format!("glint-json-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(FILE), r#"{"db": {"engine": "postgres", "name": "keep"}, "php": "8.2"}"#).unwrap();
        write(&dir, &Project { versions: vec![("php", String::from("8.4"))], ..Project::default() }).unwrap();
        let back = load(&dir).unwrap();
        assert_eq!((back.versions, back.db), (vec![("php", String::from("8.4"))], Some((Kind::Postgres, String::from("keep")))));
        fs::write(dir.join(FILE), "not json").unwrap();
        assert!(write(&dir, &Project::default()).is_err(), "a broken file is not overwritten");
        let _ = fs::remove_dir_all(&dir);
    }

    /// `GET /` with `host` as the Host header; the body.
    fn get(host: &str, port: u16) -> String {
        use std::io::{Read, Write};
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
        write!(s, "GET / HTTP/1.0\r\nHost: {host}\r\n\r\n").unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out.split("\r\n\r\n").nth(1).unwrap_or_default().to_string()
    }

    /// `glint env up` / `up` again / `down` on a Laravel-like folder, on the scratch root of
    /// `tests/cli_up.rs` (run that first: it installs PHP 8.3 and 8.4); Apache is installed
    /// here. The hosts file is left alone: the host counts as applied, as in the other tests.
    #[test]
    #[ignore]
    fn real_up() {
        let temp = std::env::temp_dir();
        let temp = fs::canonicalize(&temp).map(|p| PathBuf::from(p.to_string_lossy().trim_start_matches(r"\\?\"))).unwrap_or(temp);
        let root = temp.join("glint-up").join("real");
        for (var, dir) in [("APPDATA", "config"), ("XDG_CONFIG_HOME", "config"), ("LOCALAPPDATA", "local"), ("XDG_DATA_HOME", "local")] {
            std::env::set_var(var, root.join(dir));
        }
        if !cfg!(windows) {
            std::env::set_var("HOME", root.join("home"));
        }
        let (settings, _) = Settings::load();
        assert!(Path::new(&settings.env_root).starts_with(&root), "scratch config: {}", settings.env_root);
        let mut env = EnvState::load_as(&settings, false);
        if !env.is_installed(Kind::Apache) {
            cli::install(&mut env, Kind::Apache, "latest", &mut |m| println!("{m}")).unwrap();
        }
        let app = root.join("blog");
        let _ = fs::remove_dir_all(&app);
        fs::create_dir_all(app.join("public")).unwrap();
        fs::write(app.join("artisan"), "<?php\n").unwrap();
        fs::write(app.join("public").join("index.php"), "<?php echo 'up ', PHP_VERSION;").unwrap();
        let host = "glint-up.test";
        let sleeper = "php -r \"sleep(600);\"";
        fs::write(app.join(FILE), json!({"php": "8.4", "web": "apache", "host": host, "processes": [sleeper]}).to_string()).unwrap();
        let mut hosts = env.host_list();
        hosts.push(host.to_string());
        env.applied_hosts = hosts;
        let def = ProcDef { host: host.to_string(), command: sleeper.to_string(), with_site: true };

        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let first = up(&mut env, &app).unwrap();
            println!("up: {first}");
            let (saved, error) = super::super::sites::load(&env.sites_path());
            assert!(error.is_none(), "{error:?}");
            let site = saved.iter().find(|s| s.host == host).expect("site row in sites.tsv");
            println!("sites.tsv: {site:?}");
            assert!(site.php.starts_with("8.4.") && site.root == app.join("public") && site.web == Web::Apache);
            assert!(env.sup.is_running("apache") && env.version_running(Kind::Php, &site.php));
            let port = env.port("apache_http");
            let body = get(host, port);
            println!("GET http://{host}:{port}/ -> {body}");
            assert_eq!(body, format!("up {}", site.php));
            let pid = pid_of(&env, &def).expect("site process running");
            let apache = env.sup.pids().into_iter().find(|(k, _)| k == "apache").unwrap().1;
            let tsv = fs::read_to_string(env.sites_path()).unwrap();

            let again = up(&mut env, &app).unwrap();
            println!("up again: {again}");
            assert_eq!(again, first);
            assert_eq!(pid_of(&env, &def), Some(pid), "the site process is not started twice");
            assert_eq!(env.sup.pids().into_iter().find(|(k, _)| k == "apache").unwrap().1, apache, "apache not restarted");
            assert_eq!(fs::read_to_string(env.sites_path()).unwrap(), tsv);
            assert_eq!(env.site_procs.defs.iter().filter(|d| d.host == host).count(), 1);

            let down_line = down(&env, &app).unwrap();
            println!("down: {down_line}");
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while osprobe::pid_alive(pid) {
                assert!(std::time::Instant::now() < deadline, "site process {pid} still running");
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            assert!(pid_of(&env, &def).is_none());
            assert!(env.sup.is_running("apache"), "services stay up");
            let init_path = init(&env, &app).unwrap();
            let written = load(&app).unwrap();
            println!("init -> {}: {}", init_path.display(), fs::read_to_string(&init_path).unwrap().replace('\n', " "));
            assert_eq!((written.versions, written.web, written.processes), (vec![("php", String::from("8.4"))], Some(Web::Apache), vec![(sleeper.to_string(), true)]));
        }));
        env.stop_stack();
        if let Some(pid) = pid_of(&env, &def) {
            osprobe::kill_tree(pid);
        }
        assert!(!env.sup.is_running("apache"));
        result.unwrap();
    }
}
