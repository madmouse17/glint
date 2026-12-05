//! Starting and stopping what the engine table calls a service. Everything here dispatches on
//! `engines::Run`, never on the kind, so a new engine needs no new code path.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use super::engines::{self, Ctx, Run, Stop, ENGINES};
use super::paths::Kind;
use super::platform::run_hidden;
use super::sites::Web;
use super::{frankenphp, mysql, nginx, phpini, procs, EnvState};

/// SQL first-run: `init` on a worker, start on the UI thread, then wait for the port and `secure`.
pub(super) enum SqlPhase {
    /// Holds the root password until it moves into the secure thread.
    Init(Receiver<Result<PathBuf, String>>, String),
    Secure(Receiver<Result<(), String>>),
}

pub(super) struct SqlJob {
    pub kind: Kind,
    pub ver: String,
    pub phase: SqlPhase,
}

/// The FastCGI server of a PHP install: php-cgi pools (Windows) or php-fpm (static Unix builds).
const PHP_SERVER: &str = if cfg!(windows) { "php-cgi" } else { "php-fpm" };

/// The supervisor key of a service: one per version for databases, one per kind otherwise.
pub(super) fn svc_key(kind: Kind, ver: &str) -> String {
    let engine = engines::get(kind);
    match engine.run {
        Run::Sql(_) => format!("{}-{ver}", engine.slug),
        _ => engine.slug.to_string(),
    }
}

impl EnvState {
    pub(super) fn port(&self, key: &str) -> u16 {
        self.ports.get(key).copied().unwrap_or_else(|| engines::port_default(key))
    }

    pub(super) fn uses(&self, slug: &str) -> bool {
        self.uses.get(slug).copied().unwrap_or(true)
    }

    pub(super) fn is_installed(&self, kind: Kind) -> bool {
        self.installed.get(&kind).is_some_and(|list| !list.is_empty())
    }

    pub(super) fn versions(&self, kind: Kind) -> Vec<String> {
        self.installed.get(&kind).cloned().unwrap_or_default()
    }

    pub(super) fn sql_cnf(&self, kind: Kind, ver: &str) -> PathBuf {
        super::super::config::config_dir().join(format!("{}-{ver}-shutdown.cnf", kind.slug()))
    }

    /// `running`, `stopped`, `needs setup`, or empty for a kind without its own controls.
    pub(super) fn svc_state(&self, kind: Kind, ver: &str) -> &'static str {
        match engines::get(kind).run {
            Run::Sql(_) => {
                if self.sup.is_running(&svc_key(kind, ver)) {
                    "running"
                } else if self.sql_cnf(kind, ver).is_file() {
                    "stopped"
                } else {
                    "needs setup"
                }
            }
            Run::Simple(_) | Run::Nginx | Run::Apache | Run::Frankenphp => {
                if self.init_job.as_ref().is_some_and(|(k, v, _)| *k == kind && v == ver) {
                    "initializing…"
                } else if self.version_running(kind, ver) {
                    "running"
                } else if self.active(kind).as_deref() == Some(ver) {
                    "stopped"
                } else {
                    ""
                }
            }
            Run::None | Run::PhpPool => "",
        }
    }

    pub(super) fn version_running(&self, kind: Kind, ver: &str) -> bool {
        match engines::get(kind).run {
            Run::None => false,
            Run::PhpPool => (0..4u8).any(|i| self.sup.is_running(&procs::Svc::PhpCgi { ver: ver.to_string(), i }.key())),
            Run::Sql(_) => self.sup.is_running(&svc_key(kind, ver)),
            Run::Apache | Run::Nginx | Run::Frankenphp | Run::Simple(_) => {
                self.sup.is_running(&svc_key(kind, ver)) && self.active(kind).as_deref() == Some(ver)
            }
        }
    }

    /// The "Start" button of one installed version.
    pub(super) fn start_engine(&mut self, kind: Kind, ver: &str) -> Result<(), String> {
        let result = match engines::get(kind).run {
            Run::Sql(_) => self.start_sql(kind, ver),
            Run::Simple(_) => self.start_simple(kind, ver),
            Run::Apache | Run::Nginx | Run::Frankenphp | Run::PhpPool => self.start_web(),
            Run::None => Ok(()),
        };
        self.recheck_after_start(result.is_ok());
        result
    }

    /// Who holds the ports: now after a failed start, else once the new server had time to die.
    fn recheck_after_start(&mut self, ok: bool) {
        self.recheck_ports(if ok { Duration::from_secs(3) } else { Duration::ZERO });
    }

    pub(super) fn stop_engine(&mut self, kind: Kind, ver: &str) {
        match engines::get(kind).run {
            Run::Sql(_) => self.stop_sql(kind, ver),
            Run::Simple(_) => self.stop_simple(kind, ver),
            Run::Nginx => self.stop_nginx(),
            Run::Frankenphp => self.stop_frankenphp(),
            Run::Apache => self.sup.stop("apache", None, Duration::from_secs(3)),
            Run::PhpPool => {
                for i in 0..4u8 {
                    let key = procs::Svc::PhpCgi { ver: ver.to_string(), i }.key();
                    self.sup.stop(&key, None, Duration::from_secs(2));
                }
            }
            Run::None => {}
        }
    }

    // ---- MySQL-compatible servers -------------------------------------------------------

    /// Rewrites the ini (and the cnf port) so port changes apply, then starts the server.
    pub(super) fn start_sql_raw(&mut self, kind: Kind, ver: &str) -> Result<(), String> {
        let Some(sql) = engines::sql(kind) else { return Ok(()) };
        let label = kind.label();
        let dir = self.paths.app_dir(kind, ver);
        let datadir = self.paths.data_ver(kind, ver);
        let port = self.port(sql.port);
        let ini = mysql::write_ini(sql, &datadir, port)?;
        self.write_cnf_port(kind, ver)?;
        self.sup
            .start(procs::Svc::Named(svc_key(kind, ver)), mysql::start_command(sql, &dir, &ini), &[port])
            .map_err(|e| {
                format!(
                    "{label} {ver} not started: {e} (another database server, e.g. Laragon or FlyEnv, may be using it; stop it or change the {label} port)"
                )
            })
    }

    pub(super) fn start_sql(&mut self, kind: Kind, ver: &str) -> Result<(), String> {
        let label = kind.label();
        if !self.sql_cnf(kind, ver).is_file() {
            return Err(format!("{label} {ver} needs setup first (Environment > {label} > Set up)"));
        }
        self.start_sql_raw(kind, ver)
    }

    pub(super) fn write_cnf_port(&self, kind: Kind, ver: &str) -> Result<(), String> {
        let Some(sql) = engines::sql(kind) else { return Ok(()) };
        let cnf = self.sql_cnf(kind, ver);
        let Ok(text) = fs::read_to_string(&cnf) else {
            return Ok(());
        };
        fs::write(&cnf, super::set_port_line(&text, self.port(sql.port)))
            .map_err(|e| format!("Could not write {}: {e}", cnf.display()))
    }

    /// Graceful `mysqladmin shutdown` when the shutdown account exists; otherwise a kill.
    pub(super) fn stop_sql(&mut self, kind: Kind, ver: &str) {
        let Some(sql) = engines::sql(kind) else { return };
        let key = svc_key(kind, ver);
        if !self.sup.is_running(&key) {
            return;
        }
        let cnf = self.sql_cnf(kind, ver);
        let dir = self.paths.app_dir(kind, ver);
        if cnf.is_file() {
            self.sup.stop(
                &key,
                Some(Box::new(move || mysql::graceful_stop(sql, &dir, &cnf))),
                Duration::from_secs(20),
            );
        } else {
            self.sup.stop(&key, None, Duration::from_secs(3));
        }
    }

    pub(super) fn begin_sql_setup(&mut self, kind: Kind, ver: String) -> Result<(), String> {
        let Some(sql) = engines::sql(kind) else { return Ok(()) };
        if self.sql_job.is_some() {
            return Err(String::from("A database setup is already running"));
        }
        let pw = std::mem::take(&mut self.sql_pw);
        self.setup_open = None;
        let dir = self.paths.app_dir(kind, &ver);
        let datadir = self.paths.data_ver(kind, &ver);
        let ini = mysql::ini_path(sql, &datadir);
        let (tx, rx) = mpsc::channel();
        let initialized = ini.is_file() && fs::read_dir(&datadir).map(|mut d| d.next().is_some()).unwrap_or(false);
        if initialized {
            // An earlier setup got past init; only start + secure remain.
            let _ = tx.send(Ok(ini));
        } else {
            let port = self.port(sql.port);
            std::thread::spawn(move || {
                let _ = tx.send(mysql::init(sql, &dir, &datadir, port));
            });
        }
        self.sql_job = Some(SqlJob { kind, ver, phase: SqlPhase::Init(rx, pw) });
        Ok(())
    }

    pub(super) fn poll_sql_job(&mut self) {
        let Some(job) = self.sql_job.take() else {
            return;
        };
        let (kind, ver) = (job.kind, job.ver);
        let Some(sql) = engines::sql(kind) else { return };
        let label = kind.label();
        match job.phase {
            SqlPhase::Init(rx, pw) => match rx.try_recv() {
                Err(TryRecvError::Empty) => self.sql_job = Some(SqlJob { kind, ver, phase: SqlPhase::Init(rx, pw) }),
                Err(TryRecvError::Disconnected) => self.last_error = Some(format!("{label} init stopped")),
                Ok(Err(e)) => self.last_error = Some(e),
                Ok(Ok(_)) => match self.start_sql_raw(kind, &ver) {
                    Err(e) => self.last_error = Some(e),
                    Ok(()) => {
                        let dir = self.paths.app_dir(kind, &ver);
                        let cnf = self.sql_cnf(kind, &ver);
                        let port = self.port(sql.port);
                        let slug = kind.slug();
                        let (tx, rx) = mpsc::channel();
                        std::thread::spawn(move || {
                            let deadline = std::time::Instant::now() + Duration::from_secs(60);
                            while !super::super::services::port_open(port) {
                                if std::time::Instant::now() >= deadline {
                                    let _ = tx.send(Err(format!(
                                        "{label} did not open port {port} within 60 s; see logs\\{slug}-*.log"
                                    )));
                                    return;
                                }
                                std::thread::sleep(Duration::from_millis(250));
                            }
                            let _ = tx.send(mysql::secure(sql, &dir, port, &pw, &cnf));
                        });
                        self.sql_job = Some(SqlJob { kind, ver, phase: SqlPhase::Secure(rx) });
                    }
                },
            },
            SqlPhase::Secure(rx) => match rx.try_recv() {
                Err(TryRecvError::Empty) => self.sql_job = Some(SqlJob { kind, ver, phase: SqlPhase::Secure(rx) }),
                Err(TryRecvError::Disconnected) => self.last_error = Some(format!("{label} setup stopped")),
                Ok(Err(e)) => self.last_error = Some(e),
                Ok(Ok(())) => self.last_error = None,
            },
        }
    }

    pub(super) fn poll_init_job(&mut self) {
        let Some((kind, ver, rx)) = self.init_job.take() else { return };
        let result = match rx.try_recv() {
            Err(TryRecvError::Empty) => {
                self.init_job = Some((kind, ver, rx));
                return;
            }
            Err(TryRecvError::Disconnected) => Err(format!("{} init stopped", kind.label())),
            Ok(Err(e)) => Err(e),
            Ok(Ok(())) => self.start_simple(kind, &ver),
        };
        if let Err(e) = result {
            self.last_error = Some(e);
        }
    }

    // ---- templated services ---------------------------------------------------------------

    pub(super) fn simple_ctx(&self, kind: Kind, ver: &str) -> Ctx {
        let engine = engines::get(kind);
        let per_version = engines::simple(kind).is_some_and(|s| s.data_per_version);
        Ctx {
            dir: self.paths.app_dir(kind, ver),
            data: if per_version { self.paths.data_ver(kind, ver) } else { self.paths.data(kind) },
            conf: self.paths.conf(kind),
            logs: self.paths.logs(),
            ports: engine.ports.iter().map(|p| (p.key, self.port(p.key))).collect(),
        }
    }

    /// Writes the generated config (and the first custom file) of a templated service.
    pub(super) fn write_simple(&self, kind: Kind, ver: &str) -> Result<Ctx, String> {
        let ctx = self.simple_ctx(kind, ver);
        let Some(simple) = engines::simple(kind) else { return Ok(ctx) };
        for dir in [&ctx.data, &ctx.conf, &ctx.logs] {
            fs::create_dir_all(dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
        }
        if let Some((name, first)) = simple.custom {
            let custom = ctx.conf.join(name);
            if !custom.is_file() {
                fs::write(&custom, first).map_err(|e| format!("Could not write {}: {e}", custom.display()))?;
            }
        }
        if let Some(generate) = simple.conf {
            for (name, text) in generate(&ctx) {
                let file = ctx.conf.join(name);
                fs::write(&file, text).map_err(|e| format!("Could not write {}: {e}", file.display()))?;
            }
        }
        Ok(ctx)
    }

    pub(super) fn start_simple(&mut self, kind: Kind, ver: &str) -> Result<(), String> {
        let Some(simple) = engines::simple(kind) else { return Ok(()) };
        let label = kind.label();
        let key = svc_key(kind, ver);
        if self.sup.is_running(&key) {
            return Ok(());
        }
        let exe = engines::resolve(&self.paths.app_dir(kind, ver), simple.exe);
        if !exe.is_file() {
            return Err(format!("{} is missing", exe.display()));
        }
        let ctx = self.write_simple(kind, ver)?;
        if let Some((init, args)) = simple.init {
            if self.init_job.as_ref().is_some_and(|(k, v, _)| *k == kind && v == ver) {
                return Ok(());
            }
            let empty = fs::read_dir(&ctx.data).map(|mut d| d.next().is_none()).unwrap_or(true);
            if empty {
                if self.init_job.is_some() {
                    return Err(String::from("Another service is still being initialized"));
                }
                // `initdb` takes seconds: run it on a worker; `poll_init_job` starts the service after.
                let mut cmd = Command::new(engines::resolve(&ctx.dir, init));
                cmd.args(args.iter().map(|a| ctx.expand(a)));
                let (tx, rx) = mpsc::channel();
                std::thread::spawn(move || {
                    let result = match run_hidden(&mut cmd).stdin(Stdio::null()).output() {
                        Err(e) => Err(format!("Could not run {init}: {e}")),
                        Ok(out) if out.status.success() => Ok(()),
                        Ok(out) => {
                            let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
                            let tail: Vec<&str> = text.lines().rev().take(4).collect();
                            Err(format!("{label} {init} failed: {}", tail.into_iter().rev().collect::<Vec<_>>().join(" | ")))
                        }
                    };
                    let _ = tx.send(result);
                });
                self.init_job = Some((kind, ver.to_string(), rx));
                return Ok(());
            }
        }
        let mut cmd = Command::new(&exe);
        cmd.args(simple.args.iter().map(|a| ctx.expand(a)));
        if simple.cwd.is_empty() {
            cmd.current_dir(&ctx.dir);
        } else {
            cmd.current_dir(ctx.expand(simple.cwd));
        }
        let ports: Vec<u16> = simple.ports.iter().map(|key| ctx.port(key)).collect();
        self.sup
            .start(procs::Svc::Named(key), cmd, &ports)
            .map_err(|e| format!("{label} {ver} not started: {e}"))
    }

    pub(super) fn stop_simple(&mut self, kind: Kind, ver: &str) {
        let Some(simple) = engines::simple(kind) else { return };
        let key = svc_key(kind, ver);
        if !self.sup.is_running(&key) {
            return;
        }
        match simple.stop {
            Stop::Kill => self.sup.stop(&key, None, Duration::from_secs(3)),
            Stop::Cmd { exe, args } => {
                let ctx = self.simple_ctx(kind, ver);
                let mut cmd = Command::new(engines::resolve(&ctx.dir, exe));
                cmd.args(args.iter().map(|a| ctx.expand(a)));
                let stop = move || -> Result<(), String> {
                    run_hidden(&mut cmd)
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status()
                        .map(|_| ())
                        .map_err(|e| format!("Could not run {exe}: {e}"))
                };
                self.sup.stop(&key, Some(Box::new(stop)), Duration::from_secs(15));
            }
        }
    }

    /// The URL of a templated service's "open" button, e.g. the Mailpit inbox.
    pub(super) fn open_url(&self, kind: Kind) -> Option<(&'static str, String)> {
        let (label, url) = engines::simple(kind)?.open?;
        let ver = self.active(kind)?;
        Some((label, self.simple_ctx(kind, &ver).expand(url)))
    }

    /// Sets the service's php.ini keys in the active PHP (an explicit click, never automatic).
    pub(super) fn apply_php_ini(&mut self, kind: Kind) -> Result<String, String> {
        let simple = engines::simple(kind).ok_or_else(|| String::from("nothing to set"))?;
        let service = self.active(kind).ok_or_else(|| format!("{} is not installed", kind.label()))?;
        let php = self.active(Kind::Php).ok_or_else(|| String::from("Install PHP first"))?;
        let ctx = self.simple_ctx(kind, &service);
        let ini = self.paths.app_dir(Kind::Php, &php).join("php.ini");
        let (mut text, crlf) = super::detail::load_text(&ini)?;
        for (key, value) in simple.php_ini {
            text = phpini::set_value(&text, key, &ctx.expand(value));
        }
        super::detail::save_text(&ini, &text, crlf)?;
        if !self.restart.contains(&php) {
            self.restart.push(php.clone());
        }
        let keys: Vec<&str> = simple.php_ini.iter().map(|(k, _)| *k).collect();
        Ok(format!("php.ini of PHP {php} now has {} for {} (previous file kept as php.ini.bak)", keys.join(", "), kind.label()))
    }

    // ---- Nginx ------------------------------------------------------------------------------

    pub(super) fn nginx_root(&self) -> Result<PathBuf, String> {
        let version = self.active(Kind::Nginx).ok_or_else(|| String::from("Install Nginx first"))?;
        Ok(self.paths.app_dir(Kind::Nginx, &version))
    }

    pub(super) fn write_nginx(&self) -> Result<(), String> {
        let root = self.nginx_root()?;
        self.ensure_certs()?;
        let (http, https) = self.web_ports(Web::Nginx);
        nginx::write_all(&root, &self.paths, &self.sites, |version| self.php_ports(version), http, https, |host| self.cert_for(host))
    }

    /// `nginx -p <prefix> -c <conf>` plus what the caller adds (`-t`, `-s quit`).
    pub(super) fn nginx_command(&self) -> Result<Command, String> {
        let root = self.nginx_root()?;
        let exe = engines::resolve(&root, "nginx");
        if !exe.is_file() {
            return Err(format!("{} is missing", exe.display()));
        }
        let mut cmd = Command::new(exe);
        cmd.arg("-p")
            .arg(self.paths.data(Kind::Nginx))
            .arg("-c")
            .arg(nginx::conf_dir(&self.paths).join("nginx.conf"))
            .arg("-e")
            .arg(self.paths.logs().join("nginx-error.log"))
            .current_dir(&root);
        Ok(cmd)
    }

    pub(super) fn start_nginx(&mut self) -> Result<(), String> {
        let mut check = self.nginx_command()?;
        check.arg("-t");
        let output = run_hidden(&mut check)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("Could not run nginx -t: {e}"))?;
        if !output.status.success() {
            let text = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
            let text = text.trim();
            return Err(if text.is_empty() { String::from("nginx -t failed") } else { text.to_string() });
        }
        let (http, https) = self.web_ports(Web::Nginx);
        let mut ports = vec![http];
        if self.sites.iter().any(|s| s.web == Web::Nginx && s.ssl && self.cert_for(&s.host).is_some()) {
            ports.push(https);
        }
        let cmd = self.nginx_command()?;
        self.sup.start(procs::Svc::Named(String::from("nginx")), cmd, &ports)
    }

    /// `nginx -s quit` lets workers finish their requests; a kill follows only on timeout.
    pub(super) fn stop_nginx(&mut self) {
        if !self.sup.is_running("nginx") {
            return;
        }
        match self.nginx_command() {
            Ok(mut cmd) => {
                cmd.args(["-s", "quit"]);
                let quit = move || -> Result<(), String> {
                    run_hidden(&mut cmd)
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status()
                        .map(|_| ())
                        .map_err(|e| format!("Could not run nginx -s quit: {e}"))
                };
                self.sup.stop("nginx", Some(Box::new(quit)), Duration::from_secs(10));
            }
            Err(_) => self.sup.stop("nginx", None, Duration::from_secs(3)),
        }
    }

    // ---- FrankenPHP ---------------------------------------------------------------------------

    pub(super) fn frankenphp_root(&self) -> Result<PathBuf, String> {
        let version = self.active(Kind::Frankenphp).ok_or_else(|| String::from("Install FrankenPHP first"))?;
        Ok(self.paths.app_dir(Kind::Frankenphp, &version))
    }

    pub(super) fn write_frankenphp(&self) -> Result<(), String> {
        self.ensure_certs()?;
        let (http, https) = self.web_ports(Web::Frankenphp);
        frankenphp::write_all(&self.paths, &self.sites, http, https, |host| self.cert_for(host))
    }

    /// `frankenphp <args> --config <Caddyfile> --adapter caddyfile` for the active version.
    pub(super) fn frankenphp_command(&self, sub: &str) -> Result<Command, String> {
        let root = self.frankenphp_root()?;
        let exe = engines::resolve(&root, engines::get(Kind::Frankenphp).exe);
        if !exe.is_file() {
            return Err(format!("{} is missing", exe.display()));
        }
        let mut cmd = frankenphp::command(&root, &self.paths);
        cmd.arg(sub).args(frankenphp::config_args(&self.paths));
        Ok(cmd)
    }

    /// `frankenphp validate`: Ok(message) or the Caddyfile error, like `httpd -t`.
    pub(super) fn check_frankenphp(&self) -> Result<String, String> {
        let mut check = self.frankenphp_command("validate")?;
        let output = run_hidden(&mut check)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("Could not run frankenphp validate: {e}"))?;
        let text = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        if output.status.success() {
            return Ok(String::from("Valid configuration"));
        }
        // Caddy logs JSON lines; the reason is an error-level `msg` or an `Error:` line.
        let reason: Vec<String> = text
            .lines()
            .filter_map(|l| match serde_json::from_str::<serde_json::Value>(l) {
                Ok(v) if v.get("level").and_then(|x| x.as_str()) == Some("error") => v.get("msg").and_then(|m| m.as_str()).map(str::to_string),
                Ok(_) => None,
                Err(_) => l.starts_with("Error:").then(|| l.to_string()),
            })
            .collect();
        Err(match (reason.is_empty(), text.trim().is_empty()) {
            (false, _) => format!("frankenphp validate: {}", reason.join("\n")),
            (true, false) => text.trim().to_string(),
            (true, true) => String::from("frankenphp validate failed"),
        })
    }

    pub(super) fn start_frankenphp(&mut self) -> Result<(), String> {
        self.check_frankenphp()?;
        let (http, https) = self.web_ports(Web::Frankenphp);
        let mut ports = vec![http];
        if self.sites.iter().any(|s| s.web == Web::Frankenphp && s.ssl && self.cert_for(&s.host).is_some()) {
            ports.push(https);
        }
        let cmd = self.frankenphp_command("run")?;
        self.sup.start(procs::Svc::Named(String::from("frankenphp")), cmd, &ports)
    }

    /// No admin endpoint and no state to flush: Caddy is stopped with its process tree.
    pub(super) fn stop_frankenphp(&mut self) {
        self.sup.stop("frankenphp", None, Duration::from_secs(3));
    }

    // ---- the stack ----------------------------------------------------------------------------

    /// Services start independently: a busy database port must not keep sites down.
    pub fn start_stack(&mut self) -> Result<(), String> {
        let mut errors = Vec::new();
        let web = ENGINES
            .iter()
            .any(|e| matches!(e.run, Run::Apache | Run::Nginx | Run::Frankenphp) && self.uses(e.slug));
        if web {
            if let Err(e) = self.start_web() {
                errors.push(e);
            }
        }
        for engine in ENGINES {
            if !matches!(engine.run, Run::Sql(_) | Run::Simple(_)) || !self.uses(engine.slug) {
                continue;
            }
            let Some(ver) = self.active(engine.kind) else { continue };
            if self.sup.is_running(&svc_key(engine.kind, &ver)) {
                continue;
            }
            if let Err(e) = self.start_engine(engine.kind, &ver) {
                errors.push(e);
            }
        }
        self.recheck_after_start(errors.is_empty());
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("\n"))
        }
    }

    fn wants(&self, web: Web) -> bool {
        let has_site = self.sites.iter().any(|s| s.web == web);
        // Apache stays the default: with no web server installed, it is the one asked for.
        let fallback = web == Web::Apache && !Web::ALL.into_iter().any(|w| w != Web::Apache && self.is_installed(w.kind()));
        self.uses(web.kind().slug()) && (self.is_installed(web.kind()) || has_site || fallback)
    }

    /// PHP pools for every site, then each web server that joins the stack.
    pub(super) fn start_web(&mut self) -> Result<(), String> {
        let servers: Vec<Web> = Web::ALL.into_iter().filter(|w| self.wants(*w)).collect();
        for web in &servers {
            match web {
                Web::Apache => {
                    self.write_apache()?;
                    let httpd = engines::resolve(&self.apache_root()?, engines::get(Kind::Apache).exe);
                    if !httpd.is_file() {
                        return Err(format!("{} is missing", httpd.display()));
                    }
                }
                Web::Nginx => self.write_nginx()?,
                Web::Frankenphp => self.write_frankenphp()?,
            }
        }
        let mut work: Vec<(procs::Svc, PathBuf, u16)> = Vec::new();
        let mut versions: Vec<String> = Vec::new();
        // Proxy sites need no PHP pool.
        for php in self.sites.iter().filter_map(|site| site.php_pool()) {
            if !versions.iter().any(|v| v == php) {
                versions.push(php.to_string());
            }
        }
        for version in versions {
            if !self.versions(Kind::Php).iter().any(|v| v == &version) {
                return Err(format!("PHP {version} is not installed"));
            }
            let app = self.paths.app_dir(Kind::Php, &version);
            let cgi = engines::resolve(&app, PHP_SERVER);
            if !cgi.is_file() {
                return Err(format!("{} is missing", cgi.display()));
            }
            for (index, port) in self.php_ports(&version).into_iter().enumerate() {
                work.push((procs::Svc::PhpCgi { ver: version.clone(), i: index as u8 }, app.clone(), port));
            }
        }
        for (svc, _, port) in &work {
            if !self.sup.is_running(&svc.key()) {
                super::ensure_free(*port)?;
            }
        }
        for web in &servers {
            if !self.sup.is_running(web.kind().slug()) {
                super::ensure_free(self.web_ports(*web).0)?;
            }
        }
        let mut started: Vec<String> = Vec::new();
        let mut items: Vec<(procs::Svc, Command, Vec<u16>)> = Vec::new();
        for (svc, app, port) in work {
            if self.sup.is_running(&svc.key()) {
                continue;
            }
            let cmd = self.php_command(&svc, &app, port)?;
            started.push(svc.key());
            items.push((svc, cmd, vec![port]));
        }
        self.sup.start_group(items)?;
        for web in servers {
            if self.sup.is_running(web.kind().slug()) {
                continue;
            }
            let result = match web {
                Web::Apache => self.start_apache(),
                Web::Nginx => self.start_nginx(),
                Web::Frankenphp => self.start_frankenphp(),
            };
            if let Err(e) = result {
                for key in started {
                    self.sup.stop(&key, None, Duration::from_secs(2));
                }
                return Err(e);
            }
        }
        Ok(())
    }

    /// Windows: `php-cgi -b 127.0.0.1:<port>`, one per pool slot. Linux/macOS: one
    /// `php-fpm --nodaemonize` master per version, with a pool config written on every start.
    fn php_command(&self, svc: &procs::Svc, app: &std::path::Path, port: u16) -> Result<Command, String> {
        let mut cmd = Command::new(engines::resolve(app, PHP_SERVER));
        cmd.current_dir(app);
        if cfg!(windows) {
            cmd.arg("-b").arg(format!("127.0.0.1:{port}"));
            return Ok(cmd);
        }
        let procs::Svc::PhpCgi { ver, .. } = svc else { return Ok(cmd) };
        let conf_dir = self.paths.root.join("conf").join("php").join(ver);
        let run = self.paths.root.join("run");
        for dir in [&conf_dir, &run] {
            fs::create_dir_all(dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
        }
        let conf = conf_dir.join("php-fpm.conf");
        fs::write(&conf, phpini::fpm_conf(port, &run.join(format!("php-{ver}-fpm.pid"))))
            .map_err(|e| format!("Could not write {}: {e}", conf.display()))?;
        cmd.arg("--nodaemonize").arg("--fpm-config").arg(&conf).arg("-c").arg(app.join("php.ini"));
        Ok(cmd)
    }

    pub fn stop_stack(&mut self) {
        for engine in ENGINES {
            self.stop_kind(engine.kind);
        }
        self.last_error = None;
    }

    /// Every pool of PHP, every version of a database, the active version of anything else.
    pub(super) fn stop_kind(&mut self, kind: Kind) {
        let versions = match engines::get(kind).run {
            Run::None => return,
            Run::PhpPool => self.pool_versions(),
            Run::Sql(_) => self.versions(kind),
            Run::Apache | Run::Nginx | Run::Frankenphp | Run::Simple(_) => vec![self.active(kind).unwrap_or_default()],
        };
        for ver in versions {
            self.stop_engine(kind, &ver);
        }
    }

    /// (kind, version) of every database or templated service that is running.
    pub(super) fn running_services(&self) -> Vec<(Kind, String)> {
        let mut out = Vec::new();
        for engine in ENGINES {
            if !matches!(engine.run, Run::Sql(_) | Run::Simple(_)) {
                continue;
            }
            for ver in self.versions(engine.kind) {
                if self.version_running(engine.kind, &ver) {
                    out.push((engine.kind, ver));
                }
            }
        }
        out
    }

    pub(super) fn web_running(&self) -> bool {
        Web::ALL.into_iter().any(|w| self.sup.is_running(w.kind().slug()))
    }

    /// Web servers, PHP versions with a pool, databases and services that are up (tray status).
    pub fn running_count(&self) -> usize {
        Web::ALL.into_iter().filter(|w| self.sup.is_running(w.kind().slug())).count()
            + self.running_services().len()
            + self.pool_versions().iter().filter(|v| self.version_running(Kind::Php, v)).count()
    }

    pub fn stack_running(&self) -> bool {
        self.web_running()
            || !self.running_services().is_empty()
            || self
                .pool_versions()
                .iter()
                .any(|version| self.version_running(Kind::Php, version))
    }
}
