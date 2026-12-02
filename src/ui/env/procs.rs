use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use super::platform::{self, spawn_prep};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Svc {
    PhpCgi { ver: String, i: u8 },
    Apache,
    Mysql { ver: String },
    /// Any other engine-table service; the key is the whole identity.
    Named(String),
}

impl Svc {
    pub fn key(&self) -> String {
        match self {
            Svc::PhpCgi { ver, i } => format!("php-{ver}-{i}"),
            Svc::Apache => String::from("apache"),
            Svc::Mysql { ver } => format!("mysql-{ver}"),
            Svc::Named(key) => key.clone(),
        }
    }
}

/// A Command split into parts so a crashed PHP-CGI can be respawned.
#[derive(Clone)]
struct Spawn {
    program: OsString,
    args: Vec<OsString>,
    envs: Vec<(OsString, Option<OsString>)>,
    cwd: Option<PathBuf>,
}

impl Spawn {
    fn from_command(cmd: &Command) -> Self {
        Self {
            program: cmd.get_program().to_os_string(),
            args: cmd.get_args().map(|a| a.to_os_string()).collect(),
            envs: cmd
                .get_envs()
                .map(|(k, v)| (k.to_os_string(), v.map(|v| v.to_os_string())))
                .collect(),
            cwd: cmd.get_current_dir().map(Path::to_path_buf),
        }
    }

    fn empty() -> Self {
        Self {
            program: OsString::new(),
            args: Vec::new(),
            envs: Vec::new(),
            cwd: None,
        }
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(&self.program);
        cmd.args(&self.args);
        if let Some(cwd) = &self.cwd {
            cmd.current_dir(cwd);
        }
        for (key, value) in &self.envs {
            match value {
                Some(value) => cmd.env(key, value),
                None => cmd.env_remove(key),
            };
        }
        cmd
    }
}

struct Entry {
    svc: Svc,
    spawn: Spawn,
    child: Option<Child>,
    pid: u32,
    adopted: bool,
}

pub struct Supervisor {
    logs: PathBuf,
    running: std::collections::HashMap<String, Entry>,
    restarts: std::collections::HashMap<String, Vec<Instant>>,
}

impl Supervisor {
    pub fn new(logs: PathBuf) -> Self {
        Self {
            logs,
            running: std::collections::HashMap::new(),
            restarts: std::collections::HashMap::new(),
        }
    }

    /// Fail before spawning when a port is taken; log to `logs\<key>.log`.
    pub fn start(&mut self, svc: Svc, cmd: Command, ports: &[u16]) -> Result<(), String> {
        let key = svc.key();
        if self.running.contains_key(&key) {
            return Err(format!("{key} is already running"));
        }
        for &port in ports {
            if super::super::services::port_open(port) {
                return Err(format!("port {port} is already in use"));
            }
        }
        self.spawn_entry(svc, &Spawn::from_command(&cmd))
    }

    fn spawn_entry(&mut self, svc: Svc, spawn: &Spawn) -> Result<(), String> {
        let key = svc.key();
        fs::create_dir_all(&self.logs)
            .map_err(|e| format!("Could not create {}: {e}", self.logs.display()))?;
        let log = self.logs.join(format!("{key}.log"));
        let out = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log)
            .map_err(|e| format!("Could not open {}: {e}", log.display()))?;
        let err = out
            .try_clone()
            .map_err(|e| format!("Could not open {}: {e}", log.display()))?;
        let mut cmd = spawn.command();
        spawn_prep(&mut cmd);
        let mut child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::from(out))
            .stderr(Stdio::from(err))
            .spawn()
            .map_err(|e| format!("Could not start {key}: {e}"))?;
        let pid = child.id();
        if let Err(e) = fs::write(self.logs.join(format!("{key}.pid")), pid.to_string()) {
            kill(pid);
            let _ = child.wait();
            return Err(format!("Could not write pid file: {e}"));
        }
        self.running.insert(
            key,
            Entry {
                svc,
                spawn: spawn.clone(),
                child: Some(child),
                pid,
                adopted: false,
            },
        );
        Ok(())
    }

    pub fn stop(
        &mut self,
        key: &str,
        graceful: Option<Box<dyn FnOnce() -> Result<(), String>>>,
        timeout: Duration,
    ) {
        let Some(mut entry) = self.running.remove(key) else {
            return;
        };
        // First: a GUI watching this pid must not take the exit for a crash and respawn it.
        let _ = fs::remove_file(self.logs.join(format!("{key}.pid")));
        let graceful = match graceful {
            Some(graceful) => {
                let _ = graceful();
                true
            }
            None => false,
        };
        let wait = |entry: &mut Entry| match entry.child.as_mut() {
            Some(child) => wait_child(child, timeout),
            None => wait_pid(entry.pid, timeout),
        };
        let exited = if graceful {
            wait(&mut entry)
        } else if cfg!(windows) {
            // Console-less Windows services ignore a plain taskkill: straight to /F.
            kill(entry.pid);
            true
        } else {
            // SIGTERM lets httpd, php-fpm and mysqld shut down cleanly; SIGKILL on timeout.
            platform::kill_tree(entry.pid, false);
            wait(&mut entry)
        };
        if !exited {
            kill(entry.pid);
        }
        // Reaps it (no zombie on Unix); bounded in case the kill was refused. An adopted pid
        // is waited for too, so its ports are free when `glint env stop` returns.
        match entry.child.as_mut() {
            Some(child) => {
                let _ = wait_child(child, Duration::from_secs(2));
            }
            None => {
                let _ = wait_pid(entry.pid, Duration::from_secs(2));
            }
        }
        // Workers that outlived their master (Unix process group); no-op on Windows.
        platform::kill_group(entry.pid);
    }

    /// (key, pid) of every tracked service, sorted.
    pub fn pids(&self) -> Vec<(String, u32)> {
        let mut out: Vec<(String, u32)> = self.running.iter().map(|(k, e)| (k.clone(), e.pid)).collect();
        out.sort();
        out
    }

    pub fn is_running(&self, key: &str) -> bool {
        match self.running.get(key) {
            Some(entry) if entry.child.is_none() => process_alive(entry.pid),
            Some(_) => true,
            None => false,
        }
    }

    /// Reap dead children; restart a crashed PHP-CGI at most five times a minute.
    pub fn tick(&mut self) {
        let mut dead: Vec<String> = Vec::new();
        for (key, entry) in self.running.iter_mut() {
            let exited = match entry.child.as_mut() {
                Some(child) => matches!(child.try_wait(), Ok(Some(_))),
                None => !process_alive(entry.pid),
            };
            if exited {
                dead.push(key.clone());
            }
        }
        for key in dead {
            let Some(entry) = self.running.remove(&key) else {
                continue;
            };
            let pid_file = self.logs.join(format!("{key}.pid"));
            // No pid file: another process (`glint env stop`) stopped it on purpose.
            let stopped_elsewhere = !pid_file.exists();
            let _ = fs::remove_file(&pid_file);
            if stopped_elsewhere || entry.adopted || !matches!(entry.svc, Svc::PhpCgi { .. }) {
                continue;
            }
            let now = Instant::now();
            let recent = self.restarts.entry(key.clone()).or_default();
            recent.retain(|t| now.duration_since(*t) < Duration::from_secs(60));
            if recent.len() >= 5 {
                continue;
            }
            if self.spawn_entry(entry.svc.clone(), &entry.spawn).is_ok() {
                self.restarts.entry(key).or_default().push(now);
            }
        }
    }

    /// Keep services left running by a previous run; stopping them uses the pid.
    pub fn adopt(&mut self, logs: &Path) {
        self.logs = logs.to_path_buf();
        let Ok(entries) = fs::read_dir(logs) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("pid") {
                continue;
            }
            let Some(key) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if self.running.contains_key(key) {
                continue;
            }
            let pid = fs::read_to_string(&path)
                .ok()
                .and_then(|s| s.trim().parse::<u32>().ok());
            let Some(pid) = pid else {
                continue;
            };
            if !process_alive(pid) {
                let _ = fs::remove_file(&path);
                continue;
            }
            self.running.insert(
                key.to_string(),
                Entry {
                    svc: svc_from_key(key),
                    spawn: Spawn::empty(),
                    child: None,
                    pid,
                    adopted: true,
                },
            );
        }
    }

    /// Start all or nothing: any failure stops what this call already started.
    pub fn start_group(&mut self, items: Vec<(Svc, Command, Vec<u16>)>) -> Result<(), String> {
        let mut started: Vec<String> = Vec::new();
        for (svc, cmd, ports) in items {
            let key = svc.key();
            if let Err(e) = self.start(svc, cmd, &ports) {
                for key in started {
                    self.stop(&key, None, Duration::from_secs(5));
                }
                return Err(e);
            }
            started.push(key);
        }
        Ok(())
    }
}

impl super::EnvState {
    /// (key, root pid) of every supervised service and site process (Dashboard usage meter).
    pub fn service_pids(&self) -> Vec<(String, u32)> {
        let mut out = self.sup.pids();
        let sites = &self.site_procs;
        out.extend(sites.defs.iter().filter_map(|d| Some((d.host.clone(), sites.pid(&d.key())?))));
        out
    }
}

impl Drop for Supervisor {
    fn drop(&mut self) {
        let keys: Vec<String> = self.running.keys().cloned().collect();
        for key in keys {
            let timeout = if key.starts_with("mysql-") || key.starts_with("mariadb-") {
                Duration::from_secs(20)
            } else {
                Duration::from_secs(3)
            };
            self.stop(&key, None, timeout);
        }
    }
}

pub(super) fn svc_from_key(key: &str) -> Svc {
    if key == "apache" {
        return Svc::Apache;
    }
    if let Some(ver) = key.strip_prefix("mysql-") {
        return Svc::Mysql { ver: ver.to_string() };
    }
    if let Some(rest) = key.strip_prefix("php-") {
        if let Some((ver, i)) = rest.rsplit_once('-') {
            if let Ok(i) = i.parse() {
                return Svc::PhpCgi {
                    ver: ver.to_string(),
                    i,
                };
            }
        }
    }
    Svc::Named(key.to_string())
}

fn wait_child(child: &mut Child, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) | Err(_) => return true,
            Ok(None) => {}
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn wait_pid(pid: u32, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while process_alive(pid) {
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    true
}

/// Forced stop of the whole tree (`taskkill /T /F`, SIGKILL to the process group).
fn kill(pid: u32) {
    platform::kill_tree(pid, true);
}

fn process_alive(pid: u32) -> bool {
    platform::process_alive(pid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn temp_dir(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("glint-procs-{tag}-{}", std::process::id()))
    }

    #[cfg(windows)]
    fn dummy() -> Command {
        let mut cmd = Command::new("cmd");
        cmd.args(["/C", "ping", "-n", "30", "127.0.0.1"]);
        cmd
    }

    /// A parent with a child, like httpd or php-fpm: stopping must take both.
    #[cfg(unix)]
    fn dummy() -> Command {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "sleep 30 & wait"]);
        cmd
    }

    fn busy_port() -> (TcpListener, u16) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        (listener, port)
    }

    #[test]
    fn port_busy_refuses() {
        let (_listener, port) = busy_port();
        let mut sup = Supervisor::new(temp_dir("busy"));
        let err = sup.start(Svc::Apache, dummy(), &[port]).unwrap_err();
        assert!(err.contains(&port.to_string()), "{err}");
        let _ = fs::remove_dir_all(temp_dir("busy"));
    }

    #[test]
    fn group_rollback() {
        let (_listener, port) = busy_port();
        let dir = temp_dir("group");
        let mut sup = Supervisor::new(dir.clone());
        let php = Svc::PhpCgi {
            ver: String::from("8.3"),
            i: 0,
        };
        let items = vec![
            (php, dummy(), Vec::new()),
            (Svc::Apache, dummy(), vec![port]),
        ];
        assert!(sup.start_group(items).is_err());
        assert!(!sup.is_running("php-8.3-0"));
        let _ = fs::remove_dir_all(dir);
    }

    /// `glint env stop` removes the pid file first: the GUI must not respawn that PHP-CGI.
    #[test]
    fn no_respawn_after_external_stop() {
        let dir = temp_dir("external");
        let mut sup = Supervisor::new(dir.clone());
        let php = Svc::PhpCgi { ver: String::from("8.3"), i: 0 };
        sup.start(php, dummy(), &[]).unwrap();
        let mut other = Supervisor::new(dir.clone());
        other.adopt(&dir);
        other.stop("php-8.3-0", None, Duration::from_millis(100));
        let deadline = Instant::now() + Duration::from_secs(10);
        while sup.is_running("php-8.3-0") && Instant::now() < deadline {
            sup.tick();
            std::thread::sleep(Duration::from_millis(50));
        }
        sup.tick();
        assert!(!sup.is_running("php-8.3-0"), "respawned");
        assert!(!dir.join("php-8.3-0.pid").exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn adopt_live_pid() {
        let dir = temp_dir("adopt");
        fs::create_dir_all(&dir).unwrap();
        let mut child = dummy().spawn().unwrap();
        fs::write(dir.join("x.pid"), child.id().to_string()).unwrap();
        let mut sup = Supervisor::new(dir.clone());
        sup.adopt(&dir);
        assert!(sup.is_running("x"));
        sup.stop("x", None, Duration::from_millis(100));
        let _ = child.wait();
        let _ = fs::remove_dir_all(dir);
    }
}
