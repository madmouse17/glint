//! Environment > MySQL/MariaDB/PostgreSQL > <version>: the databases of a running server.
//! List with size, create (optionally with a user whose password is shown once), drop with
//! the name typed, import `.sql`/`.sql.gz`/`.zip` streamed into the client (and PostgreSQL
//! custom-format dumps through `pg_restore`), export, and named snapshots under
//! `<root>/snapshots/<db>/` with restore.
//!
//! The MySQL root password is asked once per session and kept in memory only. It reaches the
//! client tools through `MYSQL_PWD`, never through arguments (Task Manager shows those) and
//! never through a file. PostgreSQL runs with trust auth on 127.0.0.1 as `postgres`, so it
//! needs none; a new role's password only travels inside SQL on the client's stdin.

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use eframe::egui::{self, RichText, Ui};

use super::super::icons::Icon;
use super::super::theme::{Glass, Palette};
use super::super::{action_button, card, card_title, ghost_button, open_path};
use super::engines::{self, Run};
use super::paths::Kind;
use super::platform::run_hidden;
use super::svc::svc_key;
use super::EnvState;

const SYSTEM_DBS: [&str; 7] = ["mysql", "sys", "information_schema", "performance_schema", "postgres", "template0", "template1"];

/// How the client reaches the server. `pw` is the session's root password (MySQL only).
#[derive(Clone)]
pub struct Conn {
    pub client: PathBuf,
    pub dump: PathBuf,
    pub port: u16,
    pub pw: String,
    /// PostgreSQL: `psql`/`pg_dump`/`pg_restore` as `postgres` over trust auth.
    pub pg: bool,
}

impl Conn {
    /// MySQL: `--no-defaults` first (it must be): no stray `my.ini` changes user, host or port.
    /// PostgreSQL: `-w` fails instead of prompting should the server ever want a password.
    pub fn command(&self, exe: &Path) -> Command {
        let mut cmd = Command::new(exe);
        run_hidden(&mut cmd);
        if self.pg {
            cmd.args(["-h", "127.0.0.1", "-p", &self.port.to_string(), "-U", "postgres", "-w"]).env("PGCONNECT_TIMEOUT", "10");
        } else {
            cmd.arg("--no-defaults")
                .args(["-uroot", "-h127.0.0.1", "--protocol=TCP"])
                .arg(format!("-P{}", self.port))
                .env("MYSQL_PWD", &self.pw);
        }
        cmd
    }

    /// The client reading SQL on stdin into `db`; `batch` prints bare tab-separated rows.
    /// `psql` gets `-X` (no `.psqlrc`) and stops at the first error like the mysql client.
    pub fn client(&self, db: Option<&str>, batch: bool) -> Command {
        let mut cmd = self.command(&self.client);
        if self.pg {
            cmd.args(["-X", "-q", "-v", "ON_ERROR_STOP=1"]);
            if batch {
                cmd.args(["-A", "-t", "-F", "\t"]);
            }
            cmd.args(["-d", db.unwrap_or("postgres")]);
        } else {
            cmd.args(if batch { &["-N", "-B"][..] } else { &["--default-character-set=utf8mb4"][..] });
            cmd.args(db);
        }
        cmd
    }

    /// `mysqldump`/`pg_dump` of `db` into `dest`; a `.dump` file is PostgreSQL's custom format.
    pub fn dump_cmd(&self, db: &str, dest: &Path) -> Command {
        let mut cmd = self.command(&self.dump);
        if self.pg {
            cmd.args(["--no-owner", "--no-privileges", "-f"]).arg(dest);
            if dest.extension().is_some_and(|e| e == "dump") {
                cmd.arg("-Fc");
            }
            cmd.args(["-d", db]);
        } else {
            cmd.args(["--single-transaction", "--routines", "--triggers", "--events", "--hex-blob", "--default-character-set=utf8mb4"])
                .arg(format!("--result-file={}", dest.display()))
                .arg(db);
        }
        cmd
    }

    /// `pg_restore` of a custom-format dump into `db`, as `owner` so the app's role owns it.
    pub fn restore_cmd(&self, db: &str, file: &Path, owner: Option<&str>) -> Command {
        let mut cmd = self.command(&engines::resolve(self.dump.parent().unwrap_or(Path::new("")), "pg_restore"));
        cmd.args(["--no-owner", "--no-privileges", "-d", db]);
        if let Some(owner) = owner {
            cmd.arg(format!("--role={owner}"));
        }
        cmd.arg(file);
        cmd
    }

    /// Runs statements sent on stdin; returns the batch output (no headers, tabs).
    pub fn sql(&self, db: Option<&str>, statements: &str) -> Result<String, String> {
        let mut child = self
            .client(db, true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Could not run {}: {e}", self.client.display()))?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(statements.as_bytes());
        }
        let out = child.wait_with_output().map_err(|e| format!("the client failed: {e}"))?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            Err(last_lines(&String::from_utf8_lossy(&out.stderr), 3))
        }
    }

    /// `db` with a login user owning it (PostgreSQL) or granted all on it (MySQL).
    pub fn create_sql(&self, db: &str, user: Option<(&str, &str)>) -> String {
        if !self.pg {
            return create_sql(db, user);
        }
        match user {
            Some((user, pw)) => format!(
                "CREATE ROLE {u} LOGIN PASSWORD {p};\nCREATE DATABASE {d} OWNER {u};\n",
                u = pg_ident(user),
                p = pg_literal(pw),
                d = pg_ident(db)
            ),
            None => format!("CREATE DATABASE {};\n", pg_ident(db)),
        }
    }

    /// PostgreSQL ends the database's sessions first (13+), or the drop fails.
    pub fn drop_sql(&self, db: &str) -> String {
        if self.pg {
            format!("DROP DATABASE IF EXISTS {} WITH (FORCE);\n", pg_ident(db))
        } else {
            format!("DROP DATABASE IF EXISTS `{db}`;\n")
        }
    }

    /// The role owning `db` when it is not `postgres`: imports run as it, so the app's own
    /// role owns the tables (it could not alter tables owned by `postgres`).
    fn pg_owner(&self, db: &str) -> Result<Option<String>, String> {
        if !self.pg {
            return Ok(None);
        }
        let out = self.sql(None, &format!("SELECT pg_get_userbyid(datdba) FROM pg_database WHERE datname = {};", pg_literal(db)))?;
        let owner = out.trim();
        Ok((!owner.is_empty() && owner != "postgres").then(|| owner.to_string()))
    }
}

/// Collects a child's stderr on a thread so a full pipe never blocks it.
fn drain(mut err: impl Read + Send + 'static) -> JoinHandle<String> {
    std::thread::spawn(move || {
        let mut text = String::new();
        let _ = err.read_to_string(&mut text);
        text
    })
}

/// Waits for `child`, sending `step()` every 300 ms. A closed progress channel (the job was
/// cancelled) kills it.
fn watch(mut child: Child, progress: &Sender<String>, step: impl Fn() -> String) -> Result<(), String> {
    let err = child.stderr.take().map(drain);
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        if progress.send(step()).is_err() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(String::from("cancelled"));
        }
        std::thread::sleep(Duration::from_millis(300));
    };
    if status.success() {
        Ok(())
    } else {
        Err(last_lines(&err.and_then(|h| h.join().ok()).unwrap_or_default(), 3))
    }
}

fn last_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.contains("Using a password") && !l.contains("--ssl-verify-server-cert")).collect();
    let errors: Vec<&str> = lines.iter().copied().filter(|l| l.contains("ERROR")).collect();
    let lines = if errors.is_empty() { lines } else { errors };
    let text = lines[lines.len().saturating_sub(n)..].join(" | ");
    if text.is_empty() {
        String::from("the client exited with an error")
    } else {
        text
    }
}

/// Letters, digits, `_` and `-`, at most 63 (PostgreSQL's limit): safe inside backticks or
/// double quotes and as a folder name.
pub fn valid_db(name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > 63 || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
        return Err(format!("\"{name}\": use 1–63 letters, digits, _ or -"));
    }
    if SYSTEM_DBS.contains(&name.to_ascii_lowercase().as_str()) {
        return Err(format!("{name} is a system database"));
    }
    Ok(())
}

pub fn valid_user(name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > 32 || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return Err(format!("\"{name}\": use 1–32 letters, digits or _"));
    }
    let lower = name.to_ascii_lowercase();
    if lower == "root" || lower == "postgres" {
        return Err(format!("{name} already exists"));
    }
    if lower.starts_with("pg_") {
        return Err(String::from("PostgreSQL reserves names that start with pg_"));
    }
    Ok(())
}

/// A 20-character password for a new database user. `RandomState` keys come from the OS
/// random source; this guards a local development account, not production data.
pub fn new_password() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789";
    let mut out = String::new();
    while out.len() < 20 {
        let mut h = RandomState::new().build_hasher();
        h.write_u128(SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
        let mut v = h.finish();
        for _ in 0..6 {
            out.push(ALPHABET[(v % ALPHABET.len() as u64) as usize] as char);
            v /= ALPHABET.len() as u64;
        }
    }
    out.truncate(20);
    out
}

fn quote(s: &str) -> String {
    super::mysql::sql_quote(s)
}

/// A PostgreSQL identifier: `"name"` with `"` doubled.
pub fn pg_ident(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

/// A PostgreSQL string literal (standard-conforming): `'text'` with `'` doubled.
pub fn pg_literal(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// (name, bytes) of every user database.
pub fn list(conn: &Conn) -> Result<Vec<(String, u64)>, String> {
    let out = conn.sql(
        None,
        if conn.pg {
            "SELECT datname, pg_database_size(oid) FROM pg_database WHERE NOT datistemplate ORDER BY datname;"
        } else {
            "SELECT s.schema_name, COALESCE(SUM(t.data_length + t.index_length), 0) FROM information_schema.schemata s \
             LEFT JOIN information_schema.tables t ON t.table_schema = s.schema_name GROUP BY s.schema_name ORDER BY s.schema_name;"
        },
    )?;
    Ok(out
        .lines()
        .filter_map(|l| {
            let (name, size) = l.split_once('\t')?;
            (!SYSTEM_DBS.contains(&name)).then(|| (name.to_string(), size.trim().parse().unwrap_or(0)))
        })
        .collect())
}

pub fn create_sql(db: &str, user: Option<(&str, &str)>) -> String {
    let mut sql = format!("CREATE DATABASE `{db}` CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci;\n");
    if let Some((user, pw)) = user {
        sql.push_str(&format!(
            "CREATE USER {u}@'localhost' IDENTIFIED BY {p};\nGRANT ALL PRIVILEGES ON `{db}`.* TO {u}@'localhost';\nFLUSH PRIVILEGES;\n",
            u = quote(user),
            p = quote(pw)
        ));
    }
    sql
}

/// The decompressor (or none) that turns a dump file into SQL on a stream.
#[derive(Debug, PartialEq)]
pub enum Source {
    Sql,
    Gz,
    Zip,
    /// `pg_dump -Fc`: restored by `pg_restore`, which reads the file itself.
    Custom,
}

pub fn source_of(path: &Path) -> Result<Source, String> {
    let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    let mut magic = [0u8; 5];
    let custom = fs::File::open(path).and_then(|mut f| f.read_exact(&mut magic)).is_ok() && &magic == b"PGDMP";
    if custom || name.ends_with(".dump") || name.ends_with(".backup") {
        Ok(Source::Custom)
    } else if name.ends_with(".sql") {
        Ok(Source::Sql)
    } else if name.ends_with(".gz") {
        Ok(Source::Gz)
    } else if name.ends_with(".zip") {
        Ok(Source::Zip)
    } else {
        Err(format!("{name}: choose a .sql, .sql.gz, .zip or PostgreSQL .dump file"))
    }
}

/// The first `.sql` entry of a zip archive.
fn zip_entry(zip: &Path) -> Result<String, String> {
    let mut cmd = if cfg!(target_os = "linux") {
        let mut c = Command::new("unzip");
        c.arg("-Z1").arg(zip);
        c
    } else {
        let mut c = Command::new("tar");
        c.arg("-tf").arg(zip);
        c
    };
    let out = run_hidden(&mut cmd).stdin(Stdio::null()).output().map_err(|e| format!("Could not list {}: {e}", zip.display()))?;
    if !out.status.success() {
        return Err(format!("{} is not a readable zip: {}", zip.display(), last_lines(&String::from_utf8_lossy(&out.stderr), 2)));
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .find(|l| l.to_lowercase().ends_with(".sql"))
        .map(str::to_string)
        .ok_or_else(|| format!("{} holds no .sql file", zip.display()))
}

/// A child process whose stdout is the decompressed SQL.
fn decompressor(path: &Path, source: &Source) -> Result<Option<Child>, String> {
    let mut cmd = match source {
        Source::Sql | Source::Custom => return Ok(None),
        Source::Gz if cfg!(windows) => {
            let mut c = Command::new("powershell");
            c.args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "try { $i = [IO.File]::OpenRead($env:GLINT_DUMP); $g = New-Object IO.Compression.GZipStream($i, [IO.Compression.CompressionMode]::Decompress); $o = [Console]::OpenStandardOutput(); $g.CopyTo($o); $o.Flush(); $g.Close() } catch { [Console]::Error.WriteLine($_.Exception.InnerException.Message + ' ' + $_.Exception.Message); exit 1 }",
            ])
            .env("GLINT_DUMP", path);
            c
        }
        Source::Gz => {
            let mut c = Command::new("gzip");
            c.arg("-dc").arg(path);
            c
        }
        Source::Zip => {
            let entry = zip_entry(path)?;
            if cfg!(target_os = "linux") {
                let mut c = Command::new("unzip");
                c.arg("-p").arg(path).arg(entry);
                c
            } else {
                let mut c = Command::new("tar");
                c.arg("-xOf").arg(path).arg(entry);
                c
            }
        }
    };
    run_hidden(&mut cmd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map(Some)
        .map_err(|e| format!("Could not start the decompressor: {e}"))
}

fn mb(bytes: u64) -> String {
    if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / 1024.0 / 1024.0)
    }
}

/// Streams a dump into `db`. A failure says that the database may now be half filled.
pub fn import(conn: &Conn, db: &str, file: &Path, progress: &Sender<String>) -> Result<String, String> {
    let source = source_of(file)?;
    let total = fs::metadata(file).map_err(|e| format!("Could not read {}: {e}", file.display()))?.len();
    let owner = conn.pg_owner(db)?;
    let partial = format!("{db} may now hold part of the dump: restore a snapshot or drop it.");
    if source == Source::Custom {
        if !conn.pg {
            return Err(format!("{} is a PostgreSQL custom-format dump", file.display()));
        }
        let child = conn
            .restore_cmd(db, file, owner.as_deref())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Could not run pg_restore: {e}"))?;
        let started = Instant::now();
        watch(child, progress, || format!("Restoring {} into {db} ({} s)", mb(total), started.elapsed().as_secs()))
            .map_err(|e| format!("Import into {db} failed: {e}. {partial}"))?;
        return Ok(format!("Imported {} into {db}", mb(total)));
    }
    let mut unpack = decompressor(file, &source)?;
    let mut reader: Box<dyn Read> = match unpack.as_mut() {
        Some(child) => Box::new(child.stdout.take().ok_or("no decompressor output")?),
        None => Box::new(fs::File::open(file).map_err(|e| format!("Could not open {}: {e}", file.display()))?),
    };
    let unpack_err = unpack.as_mut().and_then(|c| c.stderr.take()).map(drain);
    let mut client = conn
        .client(Some(db), false)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Could not run {}: {e}", conn.client.display()))?;
    let client_err = client.stderr.take().map(drain);
    let mut stdin = client.stdin.take().ok_or("no client input")?;
    let mut buf = vec![0u8; 256 * 1024];
    let (mut done, mut told) = (0u64, Instant::now());
    let mut broken = None;
    if let Some(owner) = &owner {
        if let Err(e) = stdin.write_all(format!("SET ROLE {};\n", pg_ident(owner)).as_bytes()) {
            broken = Some(format!("the client stopped reading: {e}"));
        }
    }
    while broken.is_none() {
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                broken = Some(format!("reading the dump failed: {e}"));
                break;
            }
        };
        if let Err(e) = stdin.write_all(&buf[..n]) {
            broken = Some(format!("the client stopped reading: {e}"));
            break;
        }
        done += n as u64;
        if told.elapsed() >= Duration::from_millis(300) {
            told = Instant::now();
            let step = match source {
                Source::Sql => format!("Importing {} of {} ({}%)", mb(done), mb(total), done * 100 / total.max(1)),
                _ => format!("Importing: {} unpacked", mb(done)),
            };
            if progress.send(step).is_err() {
                broken = Some(String::from("cancelled"));
            }
        }
    }
    let cancelled = broken.as_deref() == Some("cancelled");
    if cancelled {
        // Not even the statement in flight runs.
        let _ = client.kill();
        if let Some(child) = unpack.as_mut() {
            let _ = child.kill();
        }
    }
    drop(stdin);
    drop(reader);
    let status = client.wait().map_err(|e| format!("the client failed: {e}"))?;
    let client_text = client_err.and_then(|h| h.join().ok()).unwrap_or_default();
    let unpack_ok = match unpack.as_mut() {
        Some(child) => child.wait().map(|s| s.success()).unwrap_or(false),
        None => true,
    };
    let unpack_text = unpack_err.and_then(|h| h.join().ok()).unwrap_or_default();
    if cancelled {
        return Err(format!("Import into {db} cancelled. {partial}"));
    }
    if !status.success() {
        return Err(format!("Import into {db} failed: {}. {partial}", last_lines(&client_text, 3)));
    }
    if !unpack_ok || broken.is_some() || done == 0 {
        let why = if !unpack_ok {
            let detail = last_lines(&unpack_text, 2);
            format!("could not unpack {} ({detail})", file.display())
        } else {
            broken.unwrap_or_else(|| String::from("the file holds no SQL"))
        };
        return Err(format!("Import into {db} stopped: {why}. {partial}"));
    }
    Ok(format!("Imported {} into {db}", mb(done)))
}

/// Writes `db` to `dest` (`.sql`), then optionally packs it: `.sql.zip` with `tar` on
/// Windows, `.sql.gz` with `gzip` elsewhere. Returns the file written.
pub fn export(conn: &Conn, db: &str, dest: &Path, compress: bool, progress: &Sender<String>) -> Result<PathBuf, String> {
    let dir = dest.parent().ok_or("no folder")?;
    fs::create_dir_all(dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    let child = conn
        .dump_cmd(db, dest)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Could not run {}: {e}", conn.dump.display()))?;
    if let Err(e) = watch(child, progress, || format!("Exporting {db}: {} written", mb(fs::metadata(dest).map(|m| m.len()).unwrap_or(0)))) {
        let _ = fs::remove_file(dest);
        return Err(format!("Export of {db} failed: {e}"));
    }
    if !compress {
        return Ok(dest.to_path_buf());
    }
    let _ = progress.send(String::from("Compressing"));
    let name = dest.file_name().ok_or("no file name")?.to_string_lossy().into_owned();
    let (packed, mut cmd) = if cfg!(windows) {
        let packed = dest.with_file_name(format!("{name}.zip"));
        let mut c = Command::new("tar");
        c.arg("-a").arg("-c").arg("-f").arg(&packed).arg("-C").arg(dir).arg(&name);
        (packed, c)
    } else {
        let mut c = Command::new("gzip");
        c.arg("-f").arg(dest);
        (dest.with_file_name(format!("{name}.gz")), c)
    };
    let out = run_hidden(&mut cmd).stdin(Stdio::null()).output().map_err(|e| format!("Could not compress: {e}"))?;
    if !out.status.success() || !packed.is_file() {
        return Err(format!("Compressing {} failed: {}", dest.display(), last_lines(&String::from_utf8_lossy(&out.stderr), 2)));
    }
    let _ = fs::remove_file(dest);
    Ok(packed)
}

/// Drop, create, import: the database becomes exactly the snapshot.
pub fn restore(conn: &Conn, db: &str, file: &Path, progress: &Sender<String>) -> Result<String, String> {
    valid_db(db)?;
    let _ = progress.send(format!("Recreating {db}"));
    let create = match conn.pg_owner(db)? {
        Some(owner) => format!("CREATE DATABASE {} OWNER {};\n", pg_ident(db), pg_ident(&owner)),
        None => conn.create_sql(db, None),
    };
    conn.sql(None, &format!("{}{create}", conn.drop_sql(db)))?;
    import(conn, db, file, progress).map(|_| format!("{db} restored from {}", file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()))
}

// ---- snapshots ------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct Snap {
    pub path: PathBuf,
    pub name: String,
    /// `YYYY-MM-DD HH:MM UTC` from the file name.
    pub when: String,
    pub size: u64,
}

/// Seconds since the epoch -> (year, month, day, hour, minute, second), UTC.
pub fn civil(secs: u64) -> (i64, u32, u32, u32, u32, u32) {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Howard Hinnant's days-to-civil.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d, (rem / 3600) as u32, (rem % 3600 / 60) as u32, (rem % 60) as u32)
}

pub fn stamp(secs: u64) -> String {
    let (y, mo, d, h, mi, s) = civil(secs);
    format!("{y:04}{mo:02}{d:02}-{h:02}{mi:02}{s:02}")
}

/// Letters, digits, `-` and `_` from what the user typed; empty becomes `snapshot`.
pub fn snap_slug(name: &str) -> String {
    let slug: String = name.trim().chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' }).collect();
    let slug = slug.trim_matches('-').chars().take(40).collect::<String>();
    if slug.is_empty() {
        String::from("snapshot")
    } else {
        slug
    }
}

pub fn snap_dir(root: &Path, db: &str) -> PathBuf {
    root.join("snapshots").join(db)
}

/// `<stamp>-<name>.sql[.zip|.gz]` (MySQL) or `<stamp>-<name>.dump` (PostgreSQL), newest first.
pub fn snapshots(root: &Path, db: &str, pg: bool) -> Vec<Snap> {
    let mut out: Vec<Snap> = fs::read_dir(snap_dir(root, db))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            let file = path.file_name()?.to_string_lossy().into_owned();
            let base = if pg {
                file.strip_suffix(".dump")
            } else {
                file.strip_suffix(".sql").or_else(|| file.strip_suffix(".sql.zip")).or_else(|| file.strip_suffix(".sql.gz"))
            }?;
            let (date, rest) = base.split_at_checked(8)?;
            let (time, name) = rest.strip_prefix('-')?.split_at_checked(6)?;
            let name = name.strip_prefix('-').unwrap_or(name).to_string();
            if !date.bytes().chain(time.bytes()).all(|b| b.is_ascii_digit()) {
                return None;
            }
            let when = format!("{}-{}-{} {}:{} UTC", &date[..4], &date[4..6], &date[6..8], &time[..2], &time[2..4]);
            Some(Snap { size: e.metadata().map(|m| m.len()).unwrap_or(0), path, name, when })
        })
        .collect();
    out.sort_by(|a, b| b.path.file_name().cmp(&a.path.file_name()));
    out
}

pub fn take_snapshot(conn: &Conn, root: &Path, db: &str, name: &str, compress: bool, progress: &Sender<String>) -> Result<PathBuf, String> {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    // PostgreSQL: the custom format, compressed already.
    let ext = if conn.pg { "dump" } else { "sql" };
    let dest = snap_dir(root, db).join(format!("{}-{}.{ext}", stamp(secs), snap_slug(name)));
    export(conn, db, &dest, compress && !conn.pg, progress)
}

// ---- UI -------------------------------------------------------------------------------------

enum Msg {
    Progress(String),
    Done(Result<String, String>),
}

struct Job {
    label: String,
    rx: Receiver<Msg>,
    progress: String,
}

#[derive(Default)]
pub struct DbTools {
    /// Supervisor key of the server the fields below belong to.
    key: String,
    /// Root passwords of this session, by server key. Memory only.
    pub(super) pws: BTreeMap<String, String>,
    /// Servers already tried with glint's default empty root password this session.
    tried_empty: std::collections::BTreeSet<String>,
    pw_input: String,
    pub(super) dbs: Vec<(String, u64)>,
    pub(super) list_rx: Option<Receiver<Result<Vec<(String, u64)>, String>>>,
    selected: Option<String>,
    new_db: String,
    new_user: bool,
    new_user_name: String,
    /// (user, password) of the user just created: shown once, then dropped.
    shown_pw: Option<(String, String)>,
    drop_typed: Option<String>,
    restore_confirm: Option<PathBuf>,
    import_path: String,
    compress: bool,
    snap_name: String,
    snaps: Vec<Snap>,
    job: Option<Job>,
    pick_rx: Option<Receiver<Result<Option<PathBuf>, String>>>,
    message: Option<(bool, String)>,
}

/// Open-file dialog for dumps (Windows; elsewhere the path is typed).
fn pick_dump() -> Result<Option<PathBuf>, String> {
    #[cfg(windows)]
    {
        let script = "Add-Type -AssemblyName System.Windows.Forms; [Console]::OutputEncoding = [Text.Encoding]::UTF8; \
            $o = New-Object System.Windows.Forms.Form -Property @{TopMost = $true}; \
            $d = New-Object System.Windows.Forms.OpenFileDialog; $d.Title = 'Import database dump'; \
            $d.Filter = 'SQL dumps (*.sql;*.sql.gz;*.gz;*.zip;*.dump)|*.sql;*.sql.gz;*.gz;*.zip;*.dump|All files (*.*)|*.*'; \
            if ($d.ShowDialog($o) -eq 'OK') { $d.FileName }";
        let out = run_hidden(Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-STA", "-Command", script]))
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("Could not open the dialog: {e}"))?;
        let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
        Ok((!path.is_empty()).then(|| PathBuf::from(path)))
    }
    #[cfg(not(windows))]
    {
        Err(String::from("No file dialog on this OS yet: type the dump's path"))
    }
}

/// Engines with a Databases card.
pub fn has_tools(kind: Kind) -> bool {
    kind == Kind::Postgres || engines::sql(kind).is_some()
}

impl EnvState {
    pub(super) fn db_conn(&self, kind: Kind, ver: &str) -> Option<Conn> {
        let dir = self.paths.app_dir(kind, ver);
        if kind == Kind::Postgres {
            let (client, dump) = (engines::resolve(&dir, "bin/psql"), engines::resolve(&dir, "bin/pg_dump"));
            return Some(Conn { client, dump, port: self.port("postgres_port"), pw: String::new(), pg: true });
        }
        let Run::Sql(sql) = engines::get(kind).run else { return None };
        let mariadb_dump = engines::resolve(&dir, "bin/mariadb-dump");
        let dump = if kind == Kind::Mariadb && mariadb_dump.is_file() { mariadb_dump } else { engines::resolve(&dir, "bin/mysqldump") };
        let pw = self.dbtools.pws.get(&svc_key(kind, ver))?.clone();
        Some(Conn { client: engines::resolve(&dir, sql.client), dump, port: self.port(sql.port), pw, pg: false })
    }

    fn db_refresh(&mut self, conn: Conn) {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(list(&conn));
        });
        self.dbtools.list_rx = Some(rx);
    }

    fn db_job(&mut self, label: impl Into<String>, work: impl FnOnce(&Sender<String>) -> Result<String, String> + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let (ptx, prx) = mpsc::channel::<String>();
            let forward = tx.clone();
            // Cancel drops the job's receiver: the relay ends, and the work's next progress
            // send fails, which stops its child process.
            let relay = std::thread::spawn(move || {
                for step in prx {
                    if forward.send(Msg::Progress(step)).is_err() {
                        break;
                    }
                }
            });
            let result = work(&ptx);
            drop(ptx);
            let _ = relay.join();
            let _ = tx.send(Msg::Done(result));
        });
        self.dbtools.job = Some(Job { label: label.into(), rx, progress: String::new() });
        self.dbtools.message = None;
    }

    fn db_poll(&mut self, conn: Option<&Conn>, ui: &Ui) {
        let t = &mut self.dbtools;
        let mut refresh = false;
        if let Some(rx) = &t.list_rx {
            match rx.try_recv() {
                Ok(Ok(dbs)) => {
                    t.dbs = dbs;
                    t.list_rx = None;
                }
                Ok(Err(e)) => {
                    t.list_rx = None;
                    let mut e = e;
                    if e.contains("Access denied") {
                        // glint sets up root without a password; ask only when that fails.
                        if t.pws.remove(&t.key).is_some_and(|pw| pw.is_empty()) {
                            e = String::from("This server's root user has a password. Enter it to continue.");
                        }
                    }
                    t.message = Some((false, e));
                }
                Err(TryRecvError::Disconnected) => t.list_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(job) = &mut t.job {
            loop {
                match job.rx.try_recv() {
                    Ok(Msg::Progress(step)) => job.progress = step,
                    Ok(Msg::Done(result)) => {
                        t.message = Some(match result {
                            Ok(text) => (true, text),
                            Err(e) => (false, e),
                        });
                        t.job = None;
                        refresh = true;
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        t.job = None;
                        break;
                    }
                }
            }
        }
        if t.job.is_some() || t.list_rx.is_some() || t.pick_rx.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(200));
        }
        if let Some(rx) = &t.pick_rx {
            match rx.try_recv() {
                Ok(Ok(Some(path))) => {
                    t.import_path = path.display().to_string();
                    t.pick_rx = None;
                }
                Ok(Ok(None)) | Err(TryRecvError::Disconnected) => t.pick_rx = None,
                Ok(Err(e)) => {
                    t.message = Some((false, e));
                    t.pick_rx = None;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if refresh {
            if let Some(conn) = conn {
                self.db_refresh(conn.clone());
            }
            self.db_snaps();
        }
    }

    fn db_snaps(&mut self) {
        let pg = self.db_conn_current().is_some_and(|c| c.pg);
        self.dbtools.snaps = match &self.dbtools.selected {
            Some(db) => snapshots(&self.paths.root, db, pg),
            None => Vec::new(),
        };
    }

    /// The "Databases" card above a MySQL/MariaDB/PostgreSQL version's files.
    pub(super) fn db_tools(&mut self, ui: &mut Ui, p: &Palette, kind: Kind, ver: &str) {
        // One per version; the supervisor key for MySQL/MariaDB.
        let key = format!("{}-{ver}", kind.slug());
        if self.dbtools.key != key {
            let pws = std::mem::take(&mut self.dbtools.pws);
            let tried_empty = std::mem::take(&mut self.dbtools.tried_empty);
            self.dbtools = DbTools { key: key.clone(), pws, tried_empty, ..DbTools::default() };
        }
        let running = self.version_running(kind, ver);
        if running && !self.dbtools.pws.contains_key(&key) && self.dbtools.tried_empty.insert(key.clone()) {
            self.dbtools.pws.insert(key.clone(), String::new());
        }
        let conn = self.db_conn(kind, ver);
        self.db_poll(conn.as_ref(), ui);
        let label = format!("{} {ver}", kind.label());
        card(ui, p, |ui| {
            ui.set_width(ui.available_width());
            card_title(ui, "Databases", &format!("Create, import, export and snapshot the databases of {label}"), p);
            ui.add_space(8.0);
            if !running {
                ui.label(RichText::new(format!("Start {label} to manage its databases.")).color(p.muted).size(11.0));
                return;
            }
            let Some(conn) = conn.clone() else {
                self.db_unlock(ui, p, kind, ver);
                return;
            };
            if self.dbtools.dbs.is_empty() && self.dbtools.list_rx.is_none() && self.dbtools.message.is_none() {
                self.db_refresh(conn.clone());
            }
            self.db_body(ui, p, &conn);
        });
    }

    fn db_unlock(&mut self, ui: &mut Ui, p: &Palette, kind: Kind, ver: &str) {
        let t = &mut self.dbtools;
        ui.label(RichText::new("Root password of this server. glint keeps it in memory until it closes; it is never written to disk.").color(p.muted).size(11.0));
        let mut go = false;
        ui.horizontal(|ui| {
            let edit = ui.add(egui::TextEdit::singleline(&mut t.pw_input).password(true).margin(egui::Margin::symmetric(8, 5)).desired_width(240.0).hint_text("root password"));
            if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                go = true;
            }
            if action_button(ui, "Unlock", Icon::Lock, true, p, true).clicked() {
                go = true;
            }
        });
        if let Some((ok, text)) = &t.message {
            ui.label(RichText::new(text).color(if *ok { p.success } else { p.danger }).size(11.0));
        }
        if go {
            let pw = std::mem::take(&mut t.pw_input);
            t.pws.insert(svc_key(kind, ver), pw);
            t.message = None;
            t.dbs.clear();
            if let Some(conn) = self.db_conn(kind, ver) {
                self.db_refresh(conn);
            }
        }
    }

    fn db_body(&mut self, ui: &mut Ui, p: &Palette, conn: &Conn) {
        let busy = self.dbtools.job.is_some();
        let root = self.paths.root.clone();
        let mut action: Option<Box<dyn FnOnce(&mut EnvState)>> = None;
        let t = &mut self.dbtools;
        ui.horizontal(|ui| {
            if ghost_button(ui, "Refresh", Icon::Refresh, p).clicked() {
                action = Some(Box::new(|s: &mut EnvState| {
                    if let Some(c) = s.db_conn_current() {
                        s.db_refresh(c);
                    }
                }));
            }
            if !conn.pg && ghost_button(ui, "Forget password", Icon::Lock, p).clicked() {
                let key = t.key.clone();
                action = Some(Box::new(move |s: &mut EnvState| {
                    s.dbtools.pws.remove(&key);
                    s.dbtools.dbs.clear();
                }));
            }
            if ghost_button(ui, "Open snapshots folder", Icon::Folder, p).clicked() {
                let dir = root.join("snapshots");
                let _ = fs::create_dir_all(&dir);
                let _ = open_path(&dir);
            }
        });
        if let Some(job) = &t.job {
            let mut cancel = false;
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("{}: {}", job.label, if job.progress.is_empty() { "working…" } else { &job.progress })).color(p.accent_text).size(11.0));
                cancel = ghost_button(ui, "Cancel", Icon::Close, p).clicked();
            });
            if cancel {
                t.message = Some((false, format!("{}: cancelled; the database may be partly changed", job.label)));
                t.job = None;
            }
        }
        if let Some((ok, text)) = &t.message {
            ui.add(egui::Label::new(RichText::new(text).color(if *ok { p.success } else { p.danger }).size(11.0)).wrap());
        }
        if let Some((user, pw)) = t.shown_pw.clone() {
            p.banner(p.warning_fill).show_glass(ui, p, |ui| {
                ui.label(RichText::new(format!("Password of {user} (shown once, glint does not keep it):")).color(p.text).size(11.0));
                ui.horizontal(|ui| {
                    let mut view = pw.as_str();
                    ui.add(egui::TextEdit::singleline(&mut view).font(egui::FontId::monospace(12.0)).desired_width(220.0));
                    if ghost_button(ui, "Copy", Icon::Copy, p).clicked() {
                        ui.ctx().copy_text(pw.clone());
                    }
                    if ghost_button(ui, "I saved it", Icon::Check, p).clicked() {
                        t.shown_pw = None;
                    }
                });
            });
        }
        ui.add_space(8.0);

        // New database.
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut t.new_db).margin(egui::Margin::symmetric(8, 5)).desired_width(180.0).hint_text("new_database"));
            ui.checkbox(&mut t.new_user, "with a user");
            if t.new_user {
                ui.add(egui::TextEdit::singleline(&mut t.new_user_name).margin(egui::Margin::symmetric(8, 5)).desired_width(140.0).hint_text("same as the database"));
            }
            if action_button(ui, "Create database", Icon::Plus, true, p, !busy).clicked() {
                let db = t.new_db.trim().to_string();
                let user = t.new_user.then(|| if t.new_user_name.trim().is_empty() { db.clone() } else { t.new_user_name.trim().to_string() });
                match valid_db(&db).and_then(|_| user.as_deref().map_or(Ok(()), valid_user)) {
                    Err(e) => t.message = Some((false, e)),
                    Ok(()) => {
                        let pw = user.as_ref().map(|_| new_password());
                        if let (Some(u), Some(pw)) = (&user, &pw) {
                            t.shown_pw = Some((u.clone(), pw.clone()));
                        }
                        t.new_db.clear();
                        t.selected = Some(db.clone());
                        let c = conn.clone();
                        action = Some(Box::new(move |s: &mut EnvState| {
                            s.db_job(format!("Create {db}"), move |_| {
                                let pair = user.as_deref().zip(pw.as_deref());
                                c.sql(None, &c.create_sql(&db, pair)).map(|_| match user {
                                    Some(u) if c.pg => format!("Created {db} and role {u} (owner of {db})"),
                                    Some(u) => format!("Created {db} and user {u} (all privileges on {db})"),
                                    None => format!("Created {db}"),
                                })
                            });
                        }));
                    }
                }
            }
        });
        ui.add_space(8.0);

        // The list.
        if t.dbs.is_empty() {
            ui.label(RichText::new(if t.list_rx.is_some() { "Reading databases…" } else { "No user databases yet." }).color(p.muted).size(11.0));
        }
        let mut pick = None;
        egui::Grid::new("db-list").num_columns(2).spacing([24.0, 4.0]).show(ui, |ui| {
            for (name, size) in &t.dbs {
                if ui.selectable_label(t.selected.as_deref() == Some(name), RichText::new(name).size(12.0)).clicked() {
                    pick = Some(name.clone());
                }
                ui.label(RichText::new(mb(*size)).color(p.muted).size(11.0));
                ui.end_row();
            }
        });
        if let Some(name) = pick {
            t.selected = Some(name);
            t.drop_typed = None;
            t.restore_confirm = None;
            action = Some(Box::new(|s: &mut EnvState| s.db_snaps()));
        }

        // The selected database.
        if let Some(db) = t.selected.clone().filter(|d| t.dbs.iter().any(|(n, _)| n == d)) {
            ui.add_space(8.0);
            ui.separator();
            ui.label(RichText::new(&db).color(p.text).font(super::super::theme::bold(13.0)));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut t.import_path).margin(egui::Margin::symmetric(8, 5)).desired_width(320.0).hint_text(if conn.pg { "dump.sql, .sql.gz, .zip or pg_dump .dump" } else { "dump.sql, dump.sql.gz or dump.zip" }));
                if t.pick_rx.is_none() && ghost_button(ui, "Browse", Icon::Folder, p).clicked() {
                    let (tx, rx) = mpsc::channel();
                    std::thread::spawn(move || {
                        let _ = tx.send(pick_dump());
                    });
                    t.pick_rx = Some(rx);
                }
                if action_button(ui, "Import", Icon::Download, false, p, !busy && !t.import_path.trim().is_empty()).clicked() {
                    let (c, file, db) = (conn.clone(), PathBuf::from(t.import_path.trim()), db.clone());
                    action = Some(Box::new(move |s: &mut EnvState| s.db_job(format!("Import into {db}"), move |tx| import(&c, &db, &file, tx))));
                }
            });
            ui.horizontal(|ui| {
                ui.checkbox(&mut t.compress, if cfg!(windows) { "Compress (.zip)" } else { "Compress (.gz)" });
                if action_button(ui, "Export", Icon::Archive, false, p, !busy).clicked() {
                    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                    let dest = root.join("exports").join(format!("{db}-{}.sql", stamp(secs)));
                    let (c, db, compress) = (conn.clone(), db.clone(), t.compress);
                    action = Some(Box::new(move |s: &mut EnvState| {
                        s.db_job(format!("Export {db}"), move |tx| export(&c, &db, &dest, compress, tx).map(|f| format!("Exported to {}", f.display())))
                    }));
                }
                if ghost_button(ui, "Open exports", Icon::Folder, p).clicked() {
                    let dir = root.join("exports");
                    let _ = fs::create_dir_all(&dir);
                    let _ = open_path(&dir);
                }
            });
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut t.snap_name).margin(egui::Margin::symmetric(8, 5)).desired_width(200.0).hint_text("before-migration"));
                if action_button(ui, "Take snapshot", Icon::Copy, false, p, !busy).clicked() {
                    let (c, db, name, compress, root) = (conn.clone(), db.clone(), std::mem::take(&mut t.snap_name), t.compress, root.clone());
                    action = Some(Box::new(move |s: &mut EnvState| {
                        s.db_job(format!("Snapshot {db}"), move |tx| take_snapshot(&c, &root, &db, &name, compress, tx).map(|f| format!("Snapshot saved: {}", f.display())))
                    }));
                }
            });
            for snap in &t.snaps {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{}  ·  {}  ·  {}", snap.name, snap.when, mb(snap.size))).size(11.0).color(p.text));
                    if t.restore_confirm.as_ref() == Some(&snap.path) {
                        ui.label(RichText::new(format!("Replace {db} with this snapshot?")).color(p.warning).size(11.0));
                        if action_button(ui, "Restore", Icon::Refresh, true, p, !busy).clicked() {
                            let (c, db, file) = (conn.clone(), db.clone(), snap.path.clone());
                            t.restore_confirm = None;
                            action = Some(Box::new(move |s: &mut EnvState| s.db_job(format!("Restore {db}"), move |tx| restore(&c, &db, &file, tx))));
                        }
                        if ghost_button(ui, "Cancel", Icon::Close, p).clicked() {
                            t.restore_confirm = None;
                        }
                    } else {
                        if ghost_button(ui, "Restore…", Icon::Refresh, p).clicked() {
                            t.restore_confirm = Some(snap.path.clone());
                        }
                        if ghost_button(ui, "Delete", Icon::Trash, p).clicked() {
                            let path = snap.path.clone();
                            action = Some(Box::new(move |s: &mut EnvState| {
                                if let Err(e) = fs::remove_file(&path) {
                                    s.dbtools.message = Some((false, format!("Could not delete {}: {e}", path.display())));
                                }
                                s.db_snaps();
                            }));
                        }
                    }
                });
            }
            ui.add_space(6.0);
            match &mut t.drop_typed {
                None => {
                    if ghost_button(ui, "Drop database…", Icon::Trash, p).clicked() {
                        t.drop_typed = Some(String::new());
                    }
                }
                Some(typed) => {
                    ui.label(RichText::new(format!("Type {db} to drop it and all its data.")).color(p.danger).size(11.0));
                    let mut confirm = false;
                    let mut cancel = false;
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(typed).margin(egui::Margin::symmetric(8, 5)).desired_width(200.0));
                        confirm = action_button(ui, "Drop", Icon::Trash, true, p, !busy && typed.as_str() == db).clicked();
                        cancel = ghost_button(ui, "Cancel", Icon::Close, p).clicked();
                    });
                    if cancel {
                        t.drop_typed = None;
                    }
                    if confirm {
                        t.drop_typed = None;
                        t.selected = None;
                        let (c, db) = (conn.clone(), db.clone());
                        action = Some(Box::new(move |s: &mut EnvState| {
                            s.db_job(format!("Drop {db}"), move |_| valid_db(&db).and_then(|_| c.sql(None, &c.drop_sql(&db))).map(|_| format!("Dropped {db}")))
                        }));
                    }
                }
            }
        }
        if let Some(action) = action {
            action(self);
        }
    }

    fn db_conn_current(&self) -> Option<Conn> {
        let (slug, ver) = self.dbtools.key.split_once('-')?;
        let kind = Kind::ALL.into_iter().find(|k| k.slug() == slug)?;
        self.db_conn(kind, ver)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn() -> Conn {
        Conn { client: PathBuf::from("mysql"), dump: PathBuf::from("mysqldump"), port: 3306, pw: String::from("s3cret pw"), pg: false }
    }

    fn pg() -> Conn {
        Conn { client: PathBuf::from("pg/bin/psql"), dump: PathBuf::from("pg/bin/pg_dump"), port: 15432, pw: String::new(), pg: true }
    }

    fn args(cmd: &Command) -> Vec<String> {
        cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn pg_quoting_and_sql() {
        assert_eq!(pg_ident("shop"), "\"shop\"");
        assert_eq!(pg_ident("a\"b"), "\"a\"\"b\"");
        assert_eq!(pg_literal("p'w\\"), "'p''w\\'");
        assert!(valid_db("shop-2").is_ok());
        for bad in ["postgres", "Template1", "a\"b", "a'b", "x=y", &"x".repeat(64)] {
            assert!(valid_db(bad).is_err(), "{bad}");
        }
        assert!(valid_db(&"x".repeat(63)).is_ok());
        for bad in ["postgres", "PG_monitor", "a-b"] {
            assert!(valid_user(bad).is_err(), "{bad}");
        }
        let c = pg();
        assert_eq!(c.create_sql("shop-2", Some(("shop", "p'w"))), "CREATE ROLE \"shop\" LOGIN PASSWORD 'p''w';\nCREATE DATABASE \"shop-2\" OWNER \"shop\";\n");
        assert_eq!(c.create_sql("shop", None), "CREATE DATABASE \"shop\";\n");
        assert_eq!(c.drop_sql("shop"), "DROP DATABASE IF EXISTS \"shop\" WITH (FORCE);\n");
        assert_eq!(conn().drop_sql("shop"), "DROP DATABASE IF EXISTS `shop`;\n");
        assert_eq!(conn().create_sql("uji_a", None), create_sql("uji_a", None));
    }

    #[test]
    fn pg_command_lines() {
        let c = pg();
        let conn_args = ["-h", "127.0.0.1", "-p", "15432", "-U", "postgres", "-w"];
        let batch = c.client(None, true);
        assert_eq!(args(&batch), [&conn_args[..], &["-X", "-q", "-v", "ON_ERROR_STOP=1", "-A", "-t", "-F", "\t", "-d", "postgres"]].concat());
        assert_eq!(batch.get_program(), "pg/bin/psql");
        assert_eq!(args(&c.client(Some("shop"), false))[7..], ["-X", "-q", "-v", "ON_ERROR_STOP=1", "-d", "shop"]);
        let plain = c.dump_cmd("shop", Path::new("out/shop.sql"));
        assert_eq!(args(&plain)[7..], ["--no-owner", "--no-privileges", "-f", "out/shop.sql", "-d", "shop"]);
        let custom = c.dump_cmd("shop", Path::new("snaps/x.dump"));
        assert_eq!(args(&custom)[7..], ["--no-owner", "--no-privileges", "-f", "snaps/x.dump", "-Fc", "-d", "shop"]);
        let restore = c.restore_cmd("shop", Path::new("snaps/x.dump"), Some("shop"));
        assert_eq!(restore.get_program(), engines::resolve(Path::new("pg/bin"), "pg_restore").as_os_str());
        assert_eq!(args(&restore)[7..], ["--no-owner", "--no-privileges", "-d", "shop", "--role=shop", "snaps/x.dump"]);
        assert!(restore.get_envs().all(|(k, _)| k != "MYSQL_PWD" && k != "PGPASSWORD"));
        // MySQL keeps its lines.
        assert_eq!(args(&conn().client(Some("shop"), true))[4..], ["-P3306", "-N", "-B", "shop"]);
        assert_eq!(args(&conn().client(Some("shop"), false))[5..], ["--default-character-set=utf8mb4", "shop"]);
        assert!(args(&conn().dump_cmd("shop", Path::new("a.sql"))).iter().any(|a| a == "--result-file=a.sql"));
    }

    #[test]
    fn password_never_in_arguments() {
        let cmd = conn().command(Path::new("mysql"));
        let args: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args[0], "--no-defaults");
        assert!(args.iter().all(|a| !a.contains("s3cret")), "{args:?}");
        let env: Vec<_> = cmd.get_envs().filter(|(k, _)| *k == "MYSQL_PWD").collect();
        assert_eq!(env.len(), 1);
    }

    #[test]
    fn names_and_sql() {
        assert!(valid_db("uji_a").is_ok() && valid_db("shop-2").is_ok());
        for bad in ["", "a b", "x`y", "mysql", "a;drop", &"x".repeat(65)] {
            assert!(valid_db(bad).is_err(), "{bad}");
        }
        assert!(valid_user("uji_a").is_ok() && valid_user("root").is_err() && valid_user("a-b").is_err());
        let sql = create_sql("uji_a", Some(("uji_a", "p'w")));
        assert!(sql.starts_with("CREATE DATABASE `uji_a` CHARACTER SET utf8mb4"), "{sql}");
        assert!(sql.contains("IDENTIFIED BY 'p\\'w'") && sql.contains("GRANT ALL PRIVILEGES ON `uji_a`.* TO 'uji_a'@'localhost'"), "{sql}");
        let a = new_password();
        assert_eq!(a.len(), 20);
        assert_ne!(a, new_password());
    }

    #[test]
    fn sources_and_snapshot_names() {
        assert_eq!(source_of(Path::new("D:/x/Dump.SQL")), Ok(Source::Sql));
        assert_eq!(source_of(Path::new("d.sql.gz")), Ok(Source::Gz));
        assert_eq!(source_of(Path::new("d.zip")), Ok(Source::Zip));
        assert!(source_of(Path::new("d.txt")).is_err());
        assert_eq!(civil(0), (1970, 1, 1, 0, 0, 0));
        assert_eq!(stamp(1_796_169_600 + 3661), "20261202-010101");
        assert_eq!(snap_slug(" before migrate!"), "before-migrate");
        assert_eq!(snap_slug("   "), "snapshot");
        let root = std::env::temp_dir().join(format!("glint-snaps-{}", std::process::id()));
        let dir = snap_dir(&root, "shop");
        fs::create_dir_all(&dir).unwrap();
        for f in ["20261201-101500-first.sql", "20261202-090000-second.sql.zip", "notes.txt", "2026-bad.sql", "20261203-080000-pg-one.dump"] {
            fs::write(dir.join(f), "x").unwrap();
        }
        let list = snapshots(&root, "shop", false);
        assert_eq!(list.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["second", "first"]);
        assert_eq!(list[1].when, "2026-12-01 10:15 UTC");
        let pg = snapshots(&root, "shop", true);
        assert_eq!(pg.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["pg-one"]);
        assert_eq!(source_of(&pg[0].path), Ok(Source::Custom));
        let sniffed = dir.join("custom.sql");
        fs::write(&sniffed, b"PGDMP\x01\x10").unwrap();
        assert_eq!(source_of(&sniffed), Ok(Source::Custom));
        let _ = fs::remove_dir_all(root);
    }

    /// `dump` as `uji.sql`, `uji.sql.gz` and `uji.zip` in `dir`.
    fn fixtures(dir: &Path, dump: &str) -> (PathBuf, PathBuf, PathBuf) {
        fs::create_dir_all(dir).unwrap();
        let sql_file = dir.join("uji.sql");
        fs::write(&sql_file, dump).unwrap();
        let gz_file = dir.join("uji.sql.gz");
        let zip_file = dir.join("uji.zip");
        let _ = fs::remove_file(&gz_file);
        let _ = fs::remove_file(&zip_file);
        #[cfg(windows)]
        {
            let script = "$i=[IO.File]::OpenRead($env:A); $o=[IO.File]::Create($env:B); $g=New-Object IO.Compression.GZipStream($o,[IO.Compression.CompressionMode]::Compress); $i.CopyTo($g); $g.Close(); $i.Close()";
            assert!(Command::new("powershell").args(["-NoProfile", "-Command", script]).env("A", &sql_file).env("B", &gz_file).status().unwrap().success());
            assert!(Command::new("tar").args(["-a", "-c", "-f"]).arg(&zip_file).arg("-C").arg(dir).arg("uji.sql").status().unwrap().success());
        }
        #[cfg(not(windows))]
        {
            assert!(Command::new("sh").arg("-c").arg("gzip -kc \"$1\" > \"$2\"").arg("x").arg(&sql_file).arg(&gz_file).status().unwrap().success());
            assert!(Command::new("zip").arg("-j").arg(&zip_file).arg(&sql_file).status().unwrap().success());
        }
        (sql_file, gz_file, zip_file)
    }

    /// PostgreSQL end to end on a scratch root, installed through glint (downloaded into the
    /// scratch root: `LOCALAPPDATA` points there too), initdb and start on port 15432. A
    /// database with its owner role, imports (.sql, .sql.gz, .zip, a broken file), export,
    /// a cancelled export, snapshot, change, restore, a custom-format import, the card laid
    /// out headlessly with the restore confirm step, drop, stop; then the port is free and no
    /// process runs from the scratch root.
    #[test]
    #[ignore]
    fn real_pg_tools() {
        use super::super::scratch;
        use super::super::super::theme;
        let local = scratch::root("pg").join("local");
        fs::create_dir_all(&local).unwrap();
        std::env::set_var("LOCALAPPDATA", &local);
        let (mut env, settings) = scratch::env("pg", &[("postgres_port", 15432)], &[Kind::Postgres]);
        let ver = env.active(Kind::Postgres).unwrap();
        let label = format!("[PostgreSQL {ver}]");
        env.start_engine(Kind::Postgres, &ver).unwrap();
        scratch::wait(&mut env, "postgres start", 300, |e| e.version_running(Kind::Postgres, &ver) || e.last_error.is_some());
        assert!(env.last_error.is_none(), "{:?}", env.last_error);
        let conn = env.db_conn(Kind::Postgres, &ver).expect("conn");
        let deadline = Instant::now() + Duration::from_secs(60);
        while conn.sql(None, "SELECT 1;").is_err() {
            assert!(Instant::now() < deadline, "postgres on 15432");
            std::thread::sleep(Duration::from_millis(250));
        }
        println!("{label} up on 15432, data {}", env.paths.data_ver(Kind::Postgres, &ver).display());
        let (tx, _rx) = mpsc::channel();
        let count = |c: &Conn, db: &str| -> String {
            c.sql(Some(db), "SELECT (SELECT COUNT(*) FROM pg_tables WHERE schemaname = 'public'), (SELECT COUNT(*) FROM t1), (SELECT COUNT(*) FROM t2);")
                .map(|o| o.split_whitespace().collect::<Vec<_>>().join("/"))
                .unwrap_or_else(|e| format!("error: {e}"))
        };
        let owners = |c: &Conn, db: &str| c.sql(Some(db), "SELECT string_agg(DISTINCT tableowner, ',') FROM pg_tables WHERE schemaname = 'public';").unwrap().trim().to_string();
        let names = |c: &Conn| list(c).unwrap().into_iter().map(|(n, _)| n).collect::<Vec<_>>();
        conn.sql(None, &format!("{}{}DROP ROLE IF EXISTS uji_pg;", conn.drop_sql("uji_pg"), conn.drop_sql("uji_pg2"))).unwrap();

        // Create with an owner role that can log in.
        let pw = new_password();
        conn.sql(None, &conn.create_sql("uji_pg", Some(("uji_pg", &pw)))).unwrap();
        let role = conn
            .sql(None, "SELECT r.rolcanlogin, r.rolpassword LIKE 'SCRAM-SHA-256$%', pg_get_userbyid(d.datdba) FROM pg_authid r, pg_database d WHERE r.rolname = 'uji_pg' AND d.datname = 'uji_pg';")
            .unwrap();
        println!("{label} role uji_pg: login/scram/db owner = {}", role.trim().replace('\t', "/"));
        assert_eq!(role.trim(), "t\tt\tuji_pg");
        let out = conn.client(Some("uji_pg"), true).args(["-U", "uji_pg", "-c", "SELECT current_user"]).stdin(Stdio::null()).output().unwrap();
        println!("{label} as uji_pg: {}", String::from_utf8_lossy(&out.stdout).trim());
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "uji_pg");
        assert!(names(&conn).contains(&String::from("uji_pg")));
        assert!(!names(&conn).iter().any(|n| n == "postgres" || n.starts_with("template")));

        // Imports, each into a fresh database owned by uji_pg.
        let mut dump = String::from("DROP TABLE IF EXISTS t1, t2;\nCREATE TABLE t1 (id SERIAL PRIMARY KEY, name VARCHAR(50));\nCREATE TABLE t2 (id INT PRIMARY KEY, note TEXT);\n");
        for i in 0..250 {
            dump.push_str(&format!("INSERT INTO t1 (name) VALUES ('row {i} ''quoted''');\n"));
        }
        for i in 0..40 {
            dump.push_str(&format!("INSERT INTO t2 VALUES ({i}, 'note {i}');\n"));
        }
        let dir = scratch::root("pg").join("dumps");
        let (sql_file, gz_file, zip_file) = fixtures(&dir, &dump);
        let fresh = format!("{}CREATE DATABASE uji_pg OWNER uji_pg;", conn.drop_sql("uji_pg"));
        for file in [&sql_file, &zip_file, &gz_file] {
            conn.sql(None, &fresh).unwrap();
            let result = import(&conn, "uji_pg", file, &tx);
            println!("{label} import {}: {result:?} -> tables/t1/t2 = {}, owner {}", file.file_name().unwrap().to_string_lossy(), count(&conn, "uji_pg"), owners(&conn, "uji_pg"));
            assert!(result.is_ok());
            assert_eq!(count(&conn, "uji_pg"), "2/250/40");
            assert_eq!(owners(&conn, "uji_pg"), "uji_pg");
        }
        let broken = dir.join("broken.sql");
        fs::write(&broken, "CREATE TABLE half (id INT);\nINSERT INTO half VALUES (1);\nTHIS IS NOT SQL;\nINSERT INTO half VALUES (2);\n").unwrap();
        let result = import(&conn, "uji_pg", &broken, &tx);
        println!("{label} broken .sql: {result:?}");
        assert!(result.as_ref().is_err_and(|e| e.contains("may now hold part") && e.contains("ERROR")), "{result:?}");
        conn.sql(Some("uji_pg"), "DROP TABLE IF EXISTS half;").unwrap();

        // Export (plain SQL), and an export cancelled through its progress channel.
        let root = env.paths.root.clone();
        let exported = export(&conn, "uji_pg", &root.join("exports").join("uji_pg-test.sql"), false, &tx).unwrap();
        let text = fs::read_to_string(&exported).unwrap();
        println!("{label} export: {} ({} bytes)", exported.display(), text.len());
        assert!(text.contains("CREATE TABLE public.t1") && !text.contains("CREATE DATABASE") && !text.contains("OWNER TO"), "export");
        let (gone, rx) = mpsc::channel();
        drop(rx);
        let cancelled = export(&conn, "uji_pg", &root.join("exports").join("uji_pg-cancel.sql"), false, &gone);
        println!("{label} cancelled export: {cancelled:?}");
        assert!(cancelled.is_err_and(|e| e.contains("cancelled")));
        assert!(!root.join("exports").join("uji_pg-cancel.sql").exists());

        // Snapshot, change, restore.
        let snap = take_snapshot(&conn, &root, "uji_pg", "before change", true, &tx).unwrap();
        let snaps = snapshots(&root, "uji_pg", true);
        println!("{label} snapshot: {} ({} listed, newest {:?} {} {} bytes)", snap.display(), snaps.len(), snaps[0].name, snaps[0].when, snaps[0].size);
        assert_eq!((snaps[0].path.as_path(), snaps[0].name.as_str()), (snap.as_path(), "before-change"));
        assert_eq!(source_of(&snap), Ok(Source::Custom));
        conn.sql(Some("uji_pg"), "DELETE FROM t1 WHERE id > 10; DROP TABLE t2;").unwrap();
        println!("{label} after the change: {}", count(&conn, "uji_pg"));
        let result = restore(&conn, "uji_pg", &snap, &tx);
        println!("{label} restore: {result:?} -> {}, owner {}", count(&conn, "uji_pg"), owners(&conn, "uji_pg"));
        assert!(result.is_ok());
        assert_eq!(count(&conn, "uji_pg"), "2/250/40");
        assert_eq!(owners(&conn, "uji_pg"), "uji_pg");
        assert_eq!(conn.pg_owner("uji_pg").unwrap().as_deref(), Some("uji_pg"));

        // A custom-format dump imported into another database.
        conn.sql(None, "CREATE DATABASE uji_pg2;").unwrap();
        let result = import(&conn, "uji_pg2", &snap, &tx);
        println!("{label} pg_restore import into uji_pg2: {result:?} -> {}", count(&conn, "uji_pg2"));
        assert_eq!(count(&conn, "uji_pg2"), "2/250/40");
        let sizes = list(&conn).unwrap();
        println!("{label} databases with size: {sizes:?}");

        // The card, laid out headlessly: list, selection with snapshots, restore confirm.
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        theme::apply(&ctx, &settings);
        let p = Palette::from_settings(&settings);
        let frame = |env: &mut EnvState| -> String {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| env.db_tools(ui, &p, Kind::Postgres, &ver));
            out.textures_delta.clear();
            out.shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        let t = Instant::now();
        while env.dbtools.dbs.is_empty() || env.dbtools.list_rx.is_some() {
            frame(&mut env);
            assert!(t.elapsed() < Duration::from_secs(20), "list: {:?}", env.dbtools.message);
            std::thread::sleep(Duration::from_millis(100));
        }
        env.dbtools.selected = Some(String::from("uji_pg"));
        env.db_snaps();
        env.dbtools.restore_confirm = Some(snap.clone());
        let text = frame(&mut env);
        let shown = text.lines().filter(|l| l.contains("uji_pg") || l.contains("before-change") || l.contains("Replace")).collect::<Vec<_>>();
        println!("{label} card: {} text shapes; {shown:?}", text.lines().count());
        for needle in ["Databases", "uji_pg2", "before-change", "Replace uji_pg with this snapshot?", "Take snapshot", "Export", "Drop database"] {
            assert!(text.contains(needle), "card lacks {needle}: {text}");
        }
        assert!(!text.contains("Forget password") && !text.contains("Root password") && !text.contains("ID clash") && !text.contains("Double use"), "{text}");

        // Drop, stop, nothing left.
        conn.sql(None, &format!("{}{}DROP ROLE uji_pg;", conn.drop_sql("uji_pg"), conn.drop_sql("uji_pg2"))).unwrap();
        assert!(!names(&conn).iter().any(|n| n.starts_with("uji_pg")));
        let logs: String = fs::read_dir(env.paths.logs()).into_iter().flatten().flatten().filter_map(|e| fs::read_to_string(e.path()).ok()).collect();
        assert!(!logs.contains(&pw), "the role's password reached a log");
        env.stop_engine(Kind::Postgres, &ver);
        let deadline = Instant::now() + Duration::from_secs(20);
        while super::super::super::services::port_open(15432) {
            assert!(Instant::now() < deadline, "15432 still open");
            std::thread::sleep(Duration::from_millis(250));
        }
        #[cfg(windows)]
        {
            let out = Command::new("powershell")
                .args(["-NoProfile", "-Command", "@(Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath -and $_.ExecutablePath.StartsWith($env:R) }).Count"])
                .env("R", scratch::root("pg"))
                .output()
                .unwrap();
            let left = String::from_utf8_lossy(&out.stdout).trim().to_string();
            println!("{label} stopped: port 15432 closed, processes left under the scratch root: {left}");
            assert_eq!(left, "0");
        }
    }

    /// Create, import (.sql, .sql.gz, .zip, and a broken file), snapshot, change, restore,
    /// drop and restore again against real servers in a scratch env root.
    /// `GLINT_DB_KINDS=mysql,mariadb` picks the servers (both by default).
    #[test]
    #[ignore]
    fn real_db_tools() {
        use super::super::scratch;
        let wanted = std::env::var("GLINT_DB_KINDS").unwrap_or_else(|_| String::from("mysql,mariadb"));
        let ports = [("mysql_port", 13406), ("mariadb_port", 13407)];
        let root_pw = "glint root pw";
        for kind in [Kind::Mysql, Kind::Mariadb] {
            if !wanted.split(',').any(|w| w == kind.slug()) {
                continue;
            }
            let (mut env, _) = scratch::env("db", &ports, &[kind]);
            let ver = env.active(kind).unwrap();
            let Run::Sql(sql) = engines::get(kind).run else { unreachable!() };
            let port = env.port(sql.port);
            if env.svc_state(kind, &ver) == "needs setup" {
                env.sql_pw = root_pw.to_string();
                env.begin_sql_setup(kind, ver.clone()).unwrap();
                scratch::wait(&mut env, "setup", 600, |e| e.sql_job.is_none());
                assert!(env.last_error.is_none(), "{:?}", env.last_error);
            } else {
                env.start_sql(kind, &ver).unwrap();
            }
            let deadline = Instant::now() + Duration::from_secs(120);
            while !super::super::super::services::port_open(port) {
                assert!(Instant::now() < deadline, "port {port}");
                std::thread::sleep(Duration::from_millis(250));
            }
            let label = format!("[{} {ver}]", kind.label());
            env.dbtools.pws.insert(svc_key(kind, &ver), root_pw.to_string());
            let conn = env.db_conn(kind, &ver).expect("conn");
            let (tx, _rx) = mpsc::channel();
            let count = |c: &Conn| -> String {
                c.sql(None, "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema = 'uji_a'; SELECT COUNT(*) FROM uji_a.t1; SELECT COUNT(*) FROM uji_a.t2;")
                    .map(|o| o.split_whitespace().collect::<Vec<_>>().join("/"))
                    .unwrap_or_else(|e| format!("error: {e}"))
            };
            conn.sql(None, "DROP DATABASE IF EXISTS uji_a; DROP USER IF EXISTS 'uji_a'@'localhost';").unwrap();

            // The password never shows in a client's command line (what Task Manager shows).
            #[cfg(windows)]
            {
                let mut probe = conn.command(&conn.client).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
                let line = Command::new("powershell")
                    .args(["-NoProfile", "-Command", &format!("(Get-CimInstance Win32_Process -Filter 'ProcessId={}').CommandLine", probe.id())])
                    .output()
                    .unwrap();
                let line = String::from_utf8_lossy(&line.stdout).trim().to_string();
                let _ = probe.kill();
                let _ = probe.wait();
                println!("{label} client command line: {line}");
                assert!(line.contains("--no-defaults") && !line.contains(root_pw), "{line}");
            }

            // Create + user.
            let user_pw = new_password();
            conn.sql(None, &create_sql("uji_a", Some(("uji_a", &user_pw)))).unwrap();
            let as_user = Conn { pw: user_pw.clone(), ..conn.clone() };
            let mut cmd = as_user.command(&conn.client);
            let out = cmd.args(["-N", "-uuji_a", "uji_a", "-e", "SELECT 1"]).output().unwrap();
            let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
            println!("{label} uji_a user: SELECT 1 -> {text}");
            assert!(out.status.success() && text == "1", "{text} {}", String::from_utf8_lossy(&out.stderr));
            assert!(list(&conn).unwrap().iter().any(|(n, _)| n == "uji_a"));

            // Dump fixtures.
            let dir = scratch::root("db").join("dumps");
            fs::create_dir_all(&dir).unwrap();
            let mut dump = String::from("DROP TABLE IF EXISTS t1, t2;\nCREATE TABLE t1 (id INT PRIMARY KEY AUTO_INCREMENT, name VARCHAR(50));\nCREATE TABLE t2 (id INT PRIMARY KEY, note TEXT);\n");
            for i in 0..250 {
                dump.push_str(&format!("INSERT INTO t1 (name) VALUES ('row {i} ''quoted''');\n"));
            }
            for i in 0..40 {
                dump.push_str(&format!("INSERT INTO t2 VALUES ({i}, 'note {i}');\n"));
            }
            let (sql_file, gz_file, zip_file) = fixtures(&dir, &dump);
            for file in [&sql_file, &gz_file, &zip_file] {
                conn.sql(None, "DROP DATABASE IF EXISTS uji_a; CREATE DATABASE uji_a;").unwrap();
                let result = import(&conn, "uji_a", file, &tx);
                println!("{label} import {}: {result:?} -> tables/t1/t2 = {}", file.file_name().unwrap().to_string_lossy(), count(&conn));
                assert!(result.is_ok());
                assert_eq!(count(&conn), "2/250/40");
            }
            let broken = dir.join("broken.sql");
            fs::write(&broken, "CREATE TABLE half (id INT);\nINSERT INTO half VALUES (1);\nTHIS IS NOT SQL;\nINSERT INTO half VALUES (2);\n").unwrap();
            let result = import(&conn, "uji_a", &broken, &tx);
            println!("{label} broken .sql: {result:?}");
            assert!(result.as_ref().is_err_and(|e| e.contains("may now hold part")), "{result:?}");
            let bad_gz = dir.join("broken.sql.gz");
            fs::write(&bad_gz, b"\x1f\x8b\x08\x00garbage").unwrap();
            let result = import(&conn, "uji_a", &bad_gz, &tx);
            println!("{label} broken .gz: {result:?}");
            assert!(result.is_err(), "{result:?}");
            conn.sql(Some("uji_a"), "DROP TABLE IF EXISTS half;").unwrap();

            // Snapshot, change, restore.
            let root = env.paths.root.clone();
            let snap = take_snapshot(&conn, &root, "uji_a", "before change", true, &tx).unwrap();
            let snaps = snapshots(&root, "uji_a", false);
            println!("{label} snapshot: {} ({} listed, newest {:?} {} {} bytes)", snap.display(), snaps.len(), snaps[0].name, snaps[0].when, snaps[0].size);
            assert_eq!(snaps[0].path, snap);
            assert_eq!(snaps[0].name, "before-change");
            conn.sql(Some("uji_a"), "DELETE FROM t1 WHERE id > 10; DROP TABLE t2;").unwrap();
            println!("{label} after the change: {}", count(&conn));
            let result = restore(&conn, "uji_a", &snap, &tx);
            println!("{label} restore: {result:?} -> {}", count(&conn));
            assert_eq!(count(&conn), "2/250/40");

            // Drop, then restore into the dropped name.
            conn.sql(None, "DROP DATABASE `uji_a`;").unwrap();
            assert!(!list(&conn).unwrap().iter().any(|(n, _)| n == "uji_a"));
            println!("{label} dropped: {}", count(&conn).chars().take(60).collect::<String>());
            restore(&conn, "uji_a", &snap, &tx).unwrap();
            println!("{label} restored after drop: {}", count(&conn));
            assert_eq!(count(&conn), "2/250/40");
            let sizes = list(&conn).unwrap();
            println!("{label} databases with size: {sizes:?}");

            // Plain export round trip.
            let exported = export(&conn, "uji_a", &root.join("exports").join("uji_a-test.sql"), false, &tx).unwrap();
            let head = fs::read_to_string(&exported).unwrap();
            assert!(head.contains("CREATE TABLE `t1`") && !head.contains("CREATE DATABASE"), "export must not pin the database name");
            conn.sql(None, "DROP DATABASE uji_a; DROP USER 'uji_a'@'localhost';").unwrap();
            env.stop_engine(kind, &ver);
        }
    }
}