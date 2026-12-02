use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use super::super::fetch::JobMsg;
use super::super::platform::{self, run_hidden};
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
    /// The datadir is never opened in place: it is copied under `scratch` (`<root>/tmp`)
    /// and the temporary mysqld runs on the copy, so the source stays byte-for-byte unchanged.
    Datadir {
        bin: PathBuf,
        datadir: PathBuf,
        scratch: PathBuf,
    },
}

const SYSTEM_DBS: [&str; 4] = ["mysql", "sys", "information_schema", "performance_schema"];
const START_TIMEOUT: Duration = Duration::from_secs(180);
const STOP_TIMEOUT: Duration = Duration::from_secs(60);

pub fn is_system_db(name: &str) -> bool {
    SYSTEM_DBS.iter().any(|s| s.eq_ignore_ascii_case(name))
}

/// Lists the source's user databases. Blocks; in `Datadir` mode it copies the datadir and
/// starts and stops a mysqld on the copy, which takes seconds, so call it from a thread.
pub fn list_databases(src: &DbSource) -> Result<Vec<String>, String> {
    let session = Session::open(src, &|_| true)?;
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
    // A failed send means the wizard is gone: treat it as a cancel.
    let say = |text: String| tx.send(JobMsg::Progress(text)).is_ok();
    let existing = databases(target_cmd(target_bin, target_cnf, "mysql"))
        .map_err(|e| format!("Could not list glint databases: {e}"))?;
    let has = |list: &[String], db: &str| list.iter().any(|n| n.eq_ignore_ascii_case(db));
    let mut todo = Vec::new();
    for db in dbs {
        if has(&existing, db) && !has(overwrite, db) {
            if !say(format!("skipped {db}: already exists in glint")) {
                return Err(String::from(CANCELLED));
            }
        } else {
            todo.push(db);
        }
    }
    if todo.is_empty() {
        // Nothing to copy: no datadir snapshot, no temporary server.
        return Ok(());
    }
    // Dropping the session stops the temporary mysqld and deletes the datadir copy.
    let session = Session::open(src, &say)?;
    let mut failed = Vec::new();
    for db in todo {
        let replace = has(&existing, db);
        if !say(format!("importing {db}")) {
            return Err(String::from(CANCELLED));
        }
        match copy_db(&session, db, target_bin, target_cnf, replace) {
            Ok(()) => {
                say(format!("imported {db}"));
            }
            Err(e) => {
                say(format!("failed {db}: {e}"));
                failed.push(db.as_str());
            }
        }
    }
    if session.server.is_some() {
        say(String::from("stopping the temporary mysqld and deleting the copy"));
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
    // `--no-tablespaces` avoids needing PROCESS; `loose-` keeps MariaDB's dump (no GTID
    // option) from refusing the GTID switch.
    dump.args([
        "--no-tablespaces",
        "--loose-set-gtid-purged=OFF",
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

fn mysqld_alive(pid: u32) -> bool {
    platform::process_name(pid).is_some_and(|name| {
        let name = name.to_ascii_lowercase();
        name.starts_with("mysqld") || name.starts_with("mariadbd")
    })
}

pub const CANCELLED: &str = "Import cancelled";

/// Removes datadir copies left by an import that crashed or was killed (`import-<pid>-<n>`
/// whose glint process is gone). Called when glint starts and before every new copy.
pub fn clean_scratch(scratch: &Path) {
    let Ok(entries) = fs::read_dir(scratch) else { return };
    let me = std::process::id();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(pid) = name.strip_prefix("import-").and_then(|r| r.split('-').next()).and_then(|p| p.parse::<u32>().ok()) else {
            continue;
        };
        if pid != me && !platform::process_alive(pid) {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

/// Bytes of the files a copy would take (pid files and sockets are skipped).
fn tree_size(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else { return 0 };
    entries
        .flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => tree_size(&e.path()),
            Ok(_) if skip_in_copy(&e.path()) => 0,
            Ok(_) => e.metadata().map(|m| if m.is_file() { m.len() } else { 0 }).unwrap_or(0),
            Err(_) => 0,
        })
        .sum()
}

fn skip_in_copy(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("pid"))
}

/// "Not enough space" text when `free` cannot hold the data dir plus 10 %.
fn space_check(size: u64, free: Option<u64>, scratch: &Path) -> Result<(), String> {
    let need = size.saturating_add(size / 10);
    match free {
        Some(free) if free < need => Err(format!(
            "Not enough free space to copy the data dir to {}: need {} MB (data dir {} MB + 10%), {} MB free",
            scratch.display(),
            need / MB,
            size / MB,
            free / MB
        )),
        _ => Ok(()),
    }
}

const MB: u64 = 1024 * 1024;

/// Copies `from` into `to` (files and folders only; the source is only read). `say` gets a
/// line every 64 MB; returning false (the wizard closed) stops the copy.
fn copy_tree(from: &Path, to: &Path, total: u64, done: &mut u64, said: &mut u64, say: &dyn Fn(String) -> bool) -> Result<(), String> {
    fs::create_dir_all(to).map_err(|e| format!("Could not create {}: {e}", to.display()))?;
    let entries = fs::read_dir(from).map_err(|e| format!("Could not read {}: {e}", from.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("Could not read {}: {e}", from.display()))?;
        let path = entry.path();
        let dest = to.join(entry.file_name());
        let kind = entry.file_type().map_err(|e| format!("Could not read {}: {e}", path.display()))?;
        if kind.is_dir() {
            copy_tree(&path, &dest, total, done, said, say)?;
            continue;
        }
        if skip_in_copy(&path) || !fs::metadata(&path).is_ok_and(|m| m.is_file()) {
            continue;
        }
        *done += fs::copy(&path, &dest).map_err(|e| format!("Could not copy {}: {e}", path.display()))?;
        if *done - *said >= 64 * MB {
            *said = *done;
            if !say(format!("copying datadir ({} of {} MB)", *done / MB, total / MB)) {
                return Err(String::from(CANCELLED));
            }
        }
    }
    Ok(())
}

/// `<scratch>/import-<pid>-<n>`: deleted when dropped, after the mysqld using it has exited.
struct Snapshot(PathBuf);

impl Snapshot {
    fn take(datadir: &Path, scratch: &Path, say: &dyn Fn(String) -> bool) -> Result<Self, String> {
        clean_scratch(scratch);
        fs::create_dir_all(scratch).map_err(|e| format!("Could not create {}: {e}", scratch.display()))?;
        let size = tree_size(datadir);
        space_check(size, platform::free_space(scratch), scratch)?;
        let snap = Self(scratch.join(format!("import-{}-{}", std::process::id(), next_id())));
        if !say(format!("copying datadir ({} MB) to {}; the original is not modified", size / MB, snap.0.display())) {
            return Err(String::from(CANCELLED));
        }
        let (mut done, mut said) = (0, 0);
        copy_tree(datadir, &snap.data(), size, &mut done, &mut said, say)?;
        Ok(snap)
    }

    fn data(&self) -> PathBuf {
        self.0.join("data")
    }
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        // Windows may hold a just-closed file for a moment after mysqld exits.
        for _ in 0..10 {
            if fs::remove_dir_all(&self.0).is_ok() || !self.0.exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(300));
        }
    }
}

/// Server and client arguments that reach the temporary mysqld without TCP: a named pipe
/// on Windows (`--enable-named-pipe` does not exist elsewhere), a unix socket on a short
/// path elsewhere (socket paths are limited to about 104 bytes).
fn local_link(id: &str, windows: bool, runtime: &Path) -> (Vec<String>, Vec<String>) {
    if windows {
        let pipe = format!("glint-import-{id}");
        (
            vec![String::from("--enable-named-pipe"), format!("--socket={pipe}")],
            vec![String::from("--protocol=PIPE"), format!("--socket={pipe}")],
        )
    } else {
        let sock = runtime.join(format!("glint-import-{id}.sock"));
        (
            vec![format!("--socket={}", sock.display())],
            vec![String::from("--protocol=SOCKET"), format!("--socket={}", sock.display())],
        )
    }
}

/// `$XDG_RUNTIME_DIR` (Linux), else the temp dir when its path is short, else `/tmp`.
fn runtime_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(dir);
    }
    let tmp = std::env::temp_dir();
    if tmp.as_os_str().len() <= 60 {
        tmp
    } else {
        PathBuf::from("/tmp")
    }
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

/// Field order matters: the snapshot is deleted last, after the child has been waited for.
struct Server {
    child: Child,
    log: TempPath,
    _pid: TempPath,
    _snapshot: Snapshot,
}

impl Session {
    fn open(src: &DbSource, say: &dyn Fn(String) -> bool) -> Result<Self, String> {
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
            DbSource::Datadir { bin, datadir, scratch } => Self::start(bin, datadir, scratch, say),
        }
    }

    fn start(bin: &Path, datadir: &Path, scratch: &Path, say: &dyn Fn(String) -> bool) -> Result<Self, String> {
        if datadir_in_use(datadir) {
            return Err(String::from("datadir is in use"));
        }
        // The source is only ever read: mysqld writes redo/undo logs and may upgrade a
        // datadir in place, so it runs on a copy.
        let snapshot = Snapshot::take(datadir, scratch, say)?;
        if !say(String::from("starting a temporary mysqld on the copy")) {
            return Err(String::from(CANCELLED));
        }
        let id = format!("{}-{}", std::process::id(), next_id());
        let (server_link, client_link) = local_link(&id, cfg!(windows), &runtime_dir());
        let log = TempPath::new("mysqld.log");
        let pid = TempPath::new("mysqld.pid");
        let out = log.file()?;
        let err = out.try_clone().map_err(|e| format!("Could not open the mysqld log: {e}"))?;
        let mut cmd = Command::new(tool(bin, "mysqld"));
        run_hidden(&mut cmd)
            .arg("--no-defaults")
            .arg(format!("--datadir={}", snapshot.data().display()))
            .args(["--skip-grant-tables", "--skip-networking", "--skip-log-bin", "--loose-mysqlx=OFF"])
            .args(&server_link)
            .arg(format!("--pid-file={}", pid.0.display()))
            .arg("--console")
            .stdin(Stdio::null())
            .stdout(out)
            .stderr(err);
        let child = cmd
            .spawn()
            .map_err(|e| format!("Could not start {}: {e}", tool(bin, "mysqld").display()))?;
        let mut args = vec![String::from("--no-defaults")];
        args.extend(client_link);
        args.push(String::from("--user=root"));
        let mut session = Self {
            bin: bin.to_path_buf(),
            args,
            _cnf: None,
            server: Some(Server { child, log, _pid: pid, _snapshot: snapshot }),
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

        let scratch = root.join("glint-root").join("tmp");
        let src = DbSource::Datadir {
            bin: bin.clone(),
            datadir: src_dir.clone(),
            scratch: scratch.clone(),
        };
        {
            // Fill the source the way its own server would (Datadir sessions only see a copy).
            let (mut server, cnf) = direct_server(&bin, &src_dir, &root);
            let out = target_cmd(&bin, &cnf, "mysql")
                .args([
                    "-e",
                    "CREATE DATABASE proyek_a; CREATE TABLE proyek_a.t (id INT PRIMARY KEY, name VARCHAR(20)); INSERT INTO proyek_a.t VALUES (1,'a'),(2,'b'),(3,'c');",
                ])
                .output()
                .unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            let busy = Session::open(&src, &|_| true).err().unwrap_or_default();
            eprintln!("open while the source server runs: {busy}");
            assert!(busy.contains("in use"), "{busy}");
            let _ = target_cmd(&bin, &cnf, "mysqladmin").arg("shutdown").status();
            server.wait().unwrap();
        }
        let before = tree_hashes(&src_dir);
        assert!(before.len() > 10, "source datadir has files");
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
        let first = run("first");
        assert!(first.contains(&String::from("imported proyek_a")));
        assert!(first.iter().any(|l| l.starts_with("copying datadir (")), "{first:?}");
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
        let after = tree_hashes(&src_dir);
        let leftovers: Vec<_> = fs::read_dir(&scratch).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
        let _ = fs::remove_dir_all(&root);
        assert_eq!(count, "3");
        assert_eq!(before, after, "the source datadir must be byte-for-byte unchanged");
        assert!(leftovers.is_empty(), "datadir copies left behind: {leftovers:?}");
    }

    /// The source's own server on a free TCP port, as Laragon would run it; returns its client cnf.
    fn direct_server(bin: &Path, datadir: &Path, root: &Path) -> (Child, PathBuf) {
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let child = Command::new(tool(bin, "mysqld"))
            .arg("--no-defaults")
            .arg(format!("--datadir={}", datadir.display()))
            .arg(format!("--port={port}"))
            .args(["--bind-address=127.0.0.1", "--loose-mysqlx=OFF", "--console"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let cnf = root.join("source.cnf");
        fs::write(&cnf, client_cnf("root", "", "127.0.0.1", port)).unwrap();
        let deadline = Instant::now() + START_TIMEOUT;
        while !target_cmd(bin, &cnf, "mysqladmin").arg("ping").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success()) {
            assert!(Instant::now() < deadline, "source server did not start");
            std::thread::sleep(Duration::from_millis(500));
        }
        (child, cnf)
    }

    /// Relative path -> (size, FNV-1a 64 of the content) for every file under `dir`.
    fn tree_hashes(dir: &Path) -> std::collections::BTreeMap<PathBuf, (u64, u64)> {
        fn walk(base: &Path, dir: &Path, out: &mut std::collections::BTreeMap<PathBuf, (u64, u64)>) {
            for entry in fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(base, &path, out);
                } else {
                    let bytes = fs::read(&path).unwrap();
                    let hash = bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3));
                    out.insert(path.strip_prefix(base).unwrap().to_path_buf(), (bytes.len() as u64, hash));
                }
            }
        }
        let mut out = std::collections::BTreeMap::new();
        walk(dir, dir, &mut out);
        out
    }

    #[test]
    fn link_args_per_os() {
        let (server, client) = local_link("7-1", true, Path::new("/run/user/1000"));
        assert_eq!(server, ["--enable-named-pipe", "--socket=glint-import-7-1"]);
        assert_eq!(client, ["--protocol=PIPE", "--socket=glint-import-7-1"]);
        let (server, client) = local_link("7-1", false, Path::new("/run/user/1000"));
        assert!(!server.iter().any(|a| a.contains("named-pipe")), "{server:?}");
        assert!(server[0].starts_with("--socket=/run/user/1000") && server[0].ends_with("glint-import-7-1.sock"), "{server:?}");
        assert_eq!(client[0], "--protocol=SOCKET");
    }

    #[test]
    fn space_needs_ten_percent_more() {
        let gb = 1024 * MB;
        assert!(space_check(10 * gb, Some(11 * gb), Path::new("x")).is_ok());
        let err = space_check(10 * gb, Some(10 * gb + 5 * MB), Path::new("x")).unwrap_err();
        assert!(err.contains("11264 MB") && err.contains("10240 MB") && err.contains("10245 MB free"), "{err}");
        assert!(space_check(10 * gb, None, Path::new("x")).is_ok());
    }

    #[test]
    fn snapshot_copies_without_pid_and_cleans_up() {
        let root = std::env::temp_dir().join(format!("glint-snap-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let src = root.join("src");
        fs::create_dir_all(src.join("db1")).unwrap();
        fs::write(src.join("ibdata1"), vec![7u8; 4096]).unwrap();
        fs::write(src.join("db1").join("t.ibd"), b"rows").unwrap();
        fs::write(src.join("host.pid"), b"123").unwrap();
        let before = tree_hashes(&src);
        let scratch = root.join("tmp");
        // A copy left by a dead glint is removed; this process's own are kept.
        fs::create_dir_all(scratch.join("import-4000000000-0")).unwrap();
        let lines = std::cell::RefCell::new(Vec::new());
        let snap = Snapshot::take(&src, &scratch, &|l| {
            lines.borrow_mut().push(l);
            true
        })
        .unwrap();
        assert!(!scratch.join("import-4000000000-0").exists());
        assert!(snap.data().join("db1").join("t.ibd").is_file() && snap.data().join("ibdata1").is_file());
        assert!(!snap.data().join("host.pid").exists());
        assert!(lines.borrow()[0].starts_with("copying datadir (0 MB)"), "{:?}", lines.borrow());
        let copy = snap.0.clone();
        drop(snap);
        assert!(!copy.exists());
        assert_eq!(before, tree_hashes(&src));
        let cancelled = Snapshot::take(&src, &scratch, &|_| false).err().unwrap_or_default();
        assert_eq!(cancelled, CANCELLED);
        assert_eq!(fs::read_dir(&scratch).unwrap().count(), 0);
        let _ = fs::remove_dir_all(&root);
    }
}
