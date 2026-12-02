use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use super::super::fetch::JobMsg;
use super::super::platform::run_hidden;
use super::version_key;

/// `bin` is a MySQL install dir (holding `bin\mysqld.exe`) or its `bin` dir.
/// The password lives in memory only; tools get it through a temp option file.
#[derive(Clone)]
pub enum DbSource {
    Running {
        bin: PathBuf,
        host: String,
        port: u16,
        user: String,
        password: String,
    },
    Datadir {
        bin: PathBuf,
        datadir: PathBuf,
    },
}

const SYSTEM_DBS: [&str; 4] = ["mysql", "sys", "information_schema", "performance_schema"];
const START_TIMEOUT: Duration = Duration::from_secs(180);
const STOP_TIMEOUT: Duration = Duration::from_secs(60);

pub fn is_system_db(name: &str) -> bool {
    SYSTEM_DBS.iter().any(|s| s.eq_ignore_ascii_case(name))
}

/// Lists the source's user databases. Blocks; in `Datadir` mode it starts and stops the
/// source mysqld, which takes seconds, so call it from a thread.
pub fn list_databases(src: &DbSource) -> Result<Vec<String>, String> {
    let session = Session::open(src)?;
    let names = databases(session.cmd("mysql"))?;
    Ok(names.into_iter().filter(|n| !is_system_db(n)).collect())
}

/// Streams each db through `mysqldump | mysql` into the target. `target_bin` is the glint
/// MySQL dir; `target_cnf` an option file with a `[client]` group (see `client_cnf`).
/// Progress lines: `importing <db>`, `imported <db>`, `skipped <db>: ...`, `failed <db>: ...`.
/// `Done(Ok(_))` when no db failed (the path is empty), else `Done(Err(summary))`.
pub fn spawn_import(
    src: DbSource,
    dbs: Vec<String>,
    target_bin: PathBuf,
    target_cnf: PathBuf,
    overwrite: Vec<String>,
) -> Receiver<JobMsg> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let result = import(&src, &dbs, &target_bin, &target_cnf, &overwrite, &tx);
        let _ = tx.send(JobMsg::Done(result.map(|()| PathBuf::new())));
    });
    rx
}

fn import(
    src: &DbSource,
    dbs: &[String],
    target_bin: &Path,
    target_cnf: &Path,
    overwrite: &[String],
    tx: &Sender<JobMsg>,
) -> Result<(), String> {
    let say = |text: String| {
        let _ = tx.send(JobMsg::Progress(text));
    };
    let existing = databases(target_cmd(target_bin, target_cnf, "mysql"))
        .map_err(|e| format!("Could not list glint databases: {e}"))?;
    let has = |list: &[String], db: &str| list.iter().any(|n| n.eq_ignore_ascii_case(db));
    if matches!(src, DbSource::Datadir { .. }) {
        say(String::from("starting the source mysqld"));
    }
    let session = Session::open(src)?;
    let mut failed = Vec::new();
    for db in dbs {
        let replace = has(&existing, db);
        if replace && !has(overwrite, db) {
            say(format!("skipped {db}: already exists in glint"));
            continue;
        }
        say(format!("importing {db}"));
        match copy_db(&session, db, target_bin, target_cnf, replace) {
            Ok(()) => say(format!("imported {db}")),
            Err(e) => {
                say(format!("failed {db}: {e}"));
                failed.push(db.as_str());
            }
        }
    }
    if session.server.is_some() {
        say(String::from("stopping the source mysqld"));
    }
    drop(session);
    if failed.is_empty() {
        Ok(())
    } else {
        Err(format!("{} of {} databases failed: {}", failed.len(), dbs.len(), failed.join(", ")))
    }
}

fn copy_db(session: &Session, db: &str, target_bin: &Path, target_cnf: &Path, replace: bool) -> Result<(), String> {
    let dump_log = TempPath::new("dump.log");
    let load_log = TempPath::new("load.log");
    let mut dump = session.cmd("mysqldump");
    dump.args([
        "--single-transaction",
        "--routines",
        "--triggers",
        "--events",
        "--hex-blob",
        "--default-character-set=utf8mb4",
        "--max-allowed-packet=1G",
    ]);
    if replace {
        dump.arg("--add-drop-database");
    }
    let mut dump = dump
        .args(["--databases", db])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(dump_log.file()?)
        .spawn()
        .map_err(|e| format!("Could not run mysqldump: {e}"))?;
    let out = dump.stdout.take().ok_or("mysqldump has no stdout")?;
    let load = target_cmd(target_bin, target_cnf, "mysql")
        .arg("--max-allowed-packet=1G")
        .stdin(Stdio::from(out))
        .stdout(Stdio::null())
        .stderr(load_log.file()?)
        .spawn();
    let mut load = match load {
        Ok(child) => child,
        Err(e) => {
            let _ = dump.kill();
            let _ = dump.wait();
            return Err(format!("Could not run mysql: {e}"));
        }
    };
    let load_ok = load.wait().is_ok_and(|s| s.success());
    let dump_ok = dump.wait().is_ok_and(|s| s.success());
    if !dump_ok {
        return Err(format!("mysqldump: {}", dump_log.tail()));
    }
    if !load_ok {
        return Err(format!("mysql: {}", load_log.tail()));
    }
    Ok(())
}

/// `[client]` option file text. Values are quoted, so any password is safe.
pub fn client_cnf(user: &str, password: &str, host: &str, port: u16) -> String {
    let q = |v: &str| format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\""));
    format!(
        "[client]\nuser={}\npassword={}\nhost={}\nport={port}\nprotocol=TCP\n",
        q(user),
        q(password),
        q(host)
    )
}

/// True when a `*.pid` file in the datadir names a live mysqld process.
pub fn datadir_in_use(datadir: &Path) -> bool {
    fs::read_dir(datadir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pid")))
        .filter_map(|p| fs::read_to_string(p).ok()?.trim().parse::<u32>().ok())
        .any(mysqld_alive)
}

#[cfg(windows)]
fn mysqld_alive(pid: u32) -> bool {
    let mut cmd = Command::new("tasklist");
    let out = run_hidden(&mut cmd)
        .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    matches!(out, Ok(out) if String::from_utf8_lossy(&out.stdout).to_ascii_lowercase().contains("\"mysqld"))
}

#[cfg(not(windows))]
fn mysqld_alive(_pid: u32) -> bool {
    false
}

/// Server version that last used the datadir: `mysql_upgrade_history` (8.0.16+) or
/// `mysql_upgrade_info` (older).
pub fn datadir_version(datadir: &Path) -> Option<String> {
    if let Some(v) = fs::read_to_string(datadir.join("mysql_upgrade_history"))
        .ok()
        .and_then(|text| version_from_history(&text))
    {
        return Some(v);
    }
    let text = fs::read_to_string(datadir.join("mysql_upgrade_info")).ok()?;
    let v = text.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    (!v.is_empty()).then(|| v.to_string())
}

fn version_from_history(text: &str) -> Option<String> {
    let json: serde_json::Value = serde_json::from_str(text).ok()?;
    let last = json.get("upgrade_history")?.as_array()?.last()?;
    Some(last.get("version")?.as_str()?.to_string())
}

/// MySQL dir for a datadir version: the exact version, else the only dir with the same
/// major.minor. `None` when unknown or ambiguous, so the wizard asks the user.
/// A newer patch upgrades the datadir in place (8.0+), so prefer an exact match.
pub fn match_binary(version: &str, bins: &[PathBuf]) -> Option<PathBuf> {
    let want = version_key(version);
    if want.len() < 2 {
        return None;
    }
    let keyed: Vec<(&PathBuf, Vec<u32>)> = bins
        .iter()
        .map(|b| (b, version_key(&b.file_name().unwrap_or_default().to_string_lossy())))
        .collect();
    if let Some((bin, _)) = keyed.iter().find(|(_, k)| *k == want) {
        return Some((*bin).clone());
    }
    let mut same = keyed.iter().filter(|(_, k)| k.len() >= 2 && k[..2] == want[..2]);
    match (same.next(), same.next()) {
        (Some((bin, _)), None) => Some((*bin).clone()),
        _ => None,
    }
}

/// Connection to a source: a temp option file, or a temporary mysqld on a named pipe.
/// Dropping it deletes the option file and shuts the mysqld down.
struct Session {
    bin: PathBuf,
    args: Vec<String>,
    _cnf: Option<TempPath>,
    server: Option<Server>,
}

struct Server {
    child: Child,
    log: TempPath,
    _pid: TempPath,
}

impl Session {
    fn open(src: &DbSource) -> Result<Self, String> {
        match src {
            DbSource::Running {
                bin,
                host,
                port,
                user,
                password,
            } => {
                let cnf = TempPath::new("source.cnf");
                fs::write(&cnf.0, client_cnf(user, password, host, *port))
                    .map_err(|e| format!("Could not write a temp option file: {e}"))?;
                Ok(Self {
                    bin: bin.clone(),
                    args: vec![format!("--defaults-file={}", cnf.0.display())],
                    _cnf: Some(cnf),
                    server: None,
                })
            }
            DbSource::Datadir { bin, datadir } => Self::start(bin, datadir),
        }
    }

    fn start(bin: &Path, datadir: &Path) -> Result<Self, String> {
        if datadir_in_use(datadir) {
            return Err(String::from("datadir is in use"));
        }
        let socket = format!("glint-import-{}-{}", std::process::id(), next_id());
        let log = TempPath::new("mysqld.log");
        let pid = TempPath::new("mysqld.pid");
        let out = log.file()?;
        let err = out.try_clone().map_err(|e| format!("Could not open the mysqld log: {e}"))?;
        let mut cmd = Command::new(tool(bin, "mysqld"));
        // Keep the source datadir as untouched as possible: no binlog, pid file in temp.
        run_hidden(&mut cmd)
            .arg("--no-defaults")
            .arg(format!("--datadir={}", datadir.display()))
            .args([
                "--skip-grant-tables",
                "--enable-named-pipe",
                &format!("--socket={socket}"),
                "--skip-networking",
                "--skip-log-bin",
                "--loose-mysqlx=OFF",
                &format!("--pid-file={}", pid.0.display()),
                "--console",
            ])
            .stdin(Stdio::null())
            .stdout(out)
            .stderr(err);
        let child = cmd
            .spawn()
            .map_err(|e| format!("Could not start {}: {e}", tool(bin, "mysqld").display()))?;
        let mut session = Self {
            bin: bin.to_path_buf(),
            args: vec![
                String::from("--no-defaults"),
                String::from("--protocol=PIPE"),
                format!("--socket={socket}"),
                String::from("--user=root"),
            ],
            _cnf: None,
            server: Some(Server { child, log, _pid: pid }),
        };
        let deadline = Instant::now() + START_TIMEOUT;
        loop {
            let server = session.server.as_mut().expect("server set above");
            let exited = server.child.try_wait().ok().flatten();
            let log = server.log.read();
            // Windows reports a locked ibdata1 as "must be writable".
            if ["Unable to lock", "must be writable", "used by another process"]
                .iter()
                .any(|p| log.contains(p))
            {
                let _ = server.child.kill();
                let _ = server.child.wait();
                session.server = None;
                return Err(String::from("datadir is in use (or not writable)"));
            }
            if let Some(status) = exited {
                let tail = server.log.tail();
                session.server = None;
                return Err(format!("mysqld stopped ({status}): {tail}"));
            }
            let ping = session
                .cmd("mysqladmin")
                .arg("ping")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            if ping.is_ok_and(|s| s.success()) {
                return Ok(session);
            }
            if Instant::now() >= deadline {
                let tail = session.server.as_ref().map(|s| s.log.tail()).unwrap_or_default();
                return Err(format!("mysqld did not start within 3 minutes: {tail}"));
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    fn cmd(&self, name: &str) -> Command {
        let mut cmd = Command::new(tool(&self.bin, name));
        run_hidden(&mut cmd).args(&self.args);
        cmd
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let Some(mut server) = self.server.take() else {
            return;
        };
        let _ = self
            .cmd("mysqladmin")
            .arg("shutdown")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let deadline = Instant::now() + STOP_TIMEOUT;
        while matches!(server.child.try_wait(), Ok(None)) {
            if Instant::now() >= deadline {
                let _ = server.child.kill();
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        let _ = server.child.wait();
    }
}

fn target_cmd(target_bin: &Path, target_cnf: &Path, name: &str) -> Command {
    let mut cmd = Command::new(tool(target_bin, name));
    run_hidden(&mut cmd).arg(format!("--defaults-file={}", target_cnf.display()));
    cmd
}

fn databases(mut cmd: Command) -> Result<Vec<String>, String> {
    let out = cmd
        .args(["-N", "-B", "-e", "SHOW DATABASES"])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Could not run mysql: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect())
}

fn tool(dir: &Path, name: &str) -> PathBuf {
    let file = |name: &str| format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let nested = dir.join("bin").join(file(name));
    if nested.is_file() {
        return nested;
    }
    // MariaDB names its tools `mariadb`, `mariadb-dump`, `mariadb-admin`.
    let maria = dir.join("bin").join(file(&name.replace("mysqldump", "mariadb-dump").replace("mysqladmin", "mariadb-admin").replace("mysql", "mariadb")));
    if maria.is_file() {
        return maria;
    }
    dir.join(file(name))
}

fn next_id() -> u32 {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Temp file deleted on drop.
struct TempPath(PathBuf);

impl TempPath {
    fn new(tag: &str) -> Self {
        let name = format!("glint-import-{}-{}-{tag}", std::process::id(), next_id());
        Self(std::env::temp_dir().join(name))
    }

    fn file(&self) -> Result<File, String> {
        File::create(&self.0).map_err(|e| format!("Could not create {}: {e}", self.0.display()))
    }

    fn read(&self) -> String {
        String::from_utf8_lossy(&fs::read(&self.0).unwrap_or_default()).into_owned()
    }

    fn tail(&self) -> String {
        let text = self.read();
        let text = text.trim();
        let start = text.len().saturating_sub(600);
        let start = (start..text.len()).find(|&i| text.is_char_boundary(i)).unwrap_or(0);
        text[start..].to_string()
    }
}

impl Drop for TempPath {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upgrade_history() {
        let text = r#"{"file_format":"1","upgrade_history":[{"date":"2026-09-16 06:33:00","version":"8.4.3","maturity":"LTS","initialize":true}]}"#;
        assert_eq!(version_from_history(text).as_deref(), Some("8.4.3"));
        assert_eq!(version_from_history("not json"), None);
    }

    #[test]
    fn match_minor() {
        let bins = vec![
            PathBuf::from("D:/x/mysql-8.0.30-winx64"),
            PathBuf::from("D:/x/mysql-8.4.3-winx64"),
        ];
        assert_eq!(match_binary("8.4.3", &bins), Some(bins[1].clone()));
        assert_eq!(match_binary("8.4.0", &bins), Some(bins[1].clone()));
        assert_eq!(match_binary("", &bins), None);
        let two = vec![
            PathBuf::from("mysql-5.7.33-winx64"),
            PathBuf::from("mysql-5.7.41-winx64"),
        ];
        assert_eq!(match_binary("5.7.33", &two), Some(two[0].clone()));
        assert_eq!(match_binary("5.7.20", &two), None);
    }

    #[test]
    fn system_dbs_hidden() {
        for name in ["mysql", "sys", "INFORMATION_SCHEMA", "performance_schema"] {
            assert!(is_system_db(name), "{name}");
        }
        assert!(!is_system_db("proyek_a"));
    }

    #[test]
    fn cnf_quotes_password() {
        let text = client_cnf("root", "a\"b\\c", "127.0.0.1", 3307);
        assert!(text.contains("password=\"a\\\"b\\\\c\"\n"), "{text}");
        assert!(text.contains("port=3307\n"), "{text}");
    }

    #[test]
    fn stale_pid_is_not_in_use() {
        let dir = std::env::temp_dir().join(format!("glint-import-pid-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        // Our own PID is alive but is not a mysqld.
        fs::write(dir.join("host.pid"), std::process::id().to_string()).unwrap();
        assert!(!datadir_in_use(&dir));
        let _ = fs::remove_dir_all(dir);
    }

    /// Real run with Laragon's MySQL 8.4.3 binaries (read-only) and two scratch datadirs:
    /// `cargo test --features gui import::db::tests::real_datadir_import -- --ignored`
    #[test]
    #[ignore]
    fn real_datadir_import() {
        let bin = PathBuf::from(r"D:\laragon\bin\mysql\mysql-8.4.3-winx64");
        let root = std::env::temp_dir().join(format!("glint-import-real-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let (src_dir, dst_dir) = (root.join("src"), root.join("dst"));
        for dir in [&src_dir, &dst_dir] {
            let status = Command::new(tool(&bin, "mysqld"))
                .arg("--no-defaults")
                .arg("--initialize-insecure")
                .arg(format!("--datadir={}", dir.display()))
                .arg("--console")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .unwrap();
            assert!(status.success(), "initialize {}", dir.display());
        }

        let src = DbSource::Datadir {
            bin: bin.clone(),
            datadir: src_dir.clone(),
        };
        {
            let session = Session::open(&src).unwrap();
            let out = session
                .cmd("mysql")
                .args([
                    "-e",
                    "CREATE DATABASE proyek_a; CREATE TABLE proyek_a.t (id INT PRIMARY KEY, name VARCHAR(20)); INSERT INTO proyek_a.t VALUES (1,'a'),(2,'b'),(3,'c');",
                ])
                .output()
                .unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            let busy = Session::open(&src).err().unwrap_or_default();
            eprintln!("second open while running: {busy}");
            assert!(busy.contains("in use"), "{busy}");
        }
        assert_eq!(list_databases(&src).unwrap(), vec![String::from("proyek_a")]);

        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let mut target = Command::new(tool(&bin, "mysqld"))
            .arg("--no-defaults")
            .arg(format!("--datadir={}", dst_dir.display()))
            .arg(format!("--port={port}"))
            .args(["--bind-address=127.0.0.1", "--loose-mysqlx=OFF", "--console"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let cnf = root.join("target.cnf");
        fs::write(&cnf, client_cnf("root", "", "127.0.0.1", port)).unwrap();
        let ping = || {
            target_cmd(&bin, &cnf, "mysqladmin")
                .arg("ping")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
        };
        let deadline = Instant::now() + START_TIMEOUT;
        while !ping() {
            assert!(Instant::now() < deadline, "target did not start");
            std::thread::sleep(Duration::from_millis(500));
        }

        let run = |label: &str| {
            let rx = spawn_import(src.clone(), vec![String::from("proyek_a")], bin.clone(), cnf.clone(), Vec::new());
            let mut lines = Vec::new();
            for msg in rx {
                match msg {
                    JobMsg::Progress(text) => {
                        eprintln!("[{label}] {text}");
                        lines.push(text);
                    }
                    JobMsg::Done(result) => {
                        eprintln!("[{label}] done: {result:?}");
                        assert!(result.is_ok(), "{result:?}");
                    }
                }
            }
            lines
        };
        assert!(run("first").contains(&String::from("imported proyek_a")));
        assert!(run("second").iter().any(|l| l.starts_with("skipped proyek_a")));

        let out = target_cmd(&bin, &cnf, "mysql")
            .args(["-N", "-B", "-e", "SELECT COUNT(*) FROM proyek_a.t"])
            .output()
            .unwrap();
        let count = String::from_utf8_lossy(&out.stdout).trim().to_string();
        eprintln!("target row count: {count}");

        let _ = target_cmd(&bin, &cnf, "mysqladmin").arg("shutdown").status();
        let stopped = target.wait().unwrap();
        eprintln!("target exit: {stopped}");
        assert!(!datadir_in_use(&src_dir));
        let _ = fs::remove_dir_all(&root);
        assert_eq!(count, "3");
    }
}
