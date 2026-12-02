//! MySQL-compatible servers (MySQL, MariaDB). What differs between them is the `Sql` row
//! of the engine table; the lifecycle here is shared.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use super::engines::{resolve, Sql};
use super::platform::run_hidden;

fn slashes(path: &Path) -> String {
    path.display().to_string().replace('\\', "/")
}

fn check(out: Output, what: &str) -> Result<Output, String> {
    if out.status.success() {
        return Ok(out);
    }
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let tail: Vec<&str> = text.lines().rev().take(5).collect();
    let tail: Vec<&str> = tail.into_iter().rev().collect();
    Err(format!("{what} failed: {}", tail.join(" | ")))
}

/// glint owns datadir/port/bind-address; user settings come last from `<stem>-<ver>.custom.ini`.
pub fn my_ini(sql: &Sql, datadir: &Path, port: u16) -> String {
    my_ini_for(sql, datadir, port, cfg!(unix))
}

/// On Unix the server also gets its own socket next to the datadir: the default
/// `/tmp/mysql.sock` would clash with a system MySQL. Clients still use TCP.
pub fn my_ini_for(sql: &Sql, datadir: &Path, port: u16, unix: bool) -> String {
    let socket = if unix { format!("socket=\"{}\"\n", slashes(&socket_path(datadir))) } else { String::new() };
    format!(
        "[mysqld]\ndatadir=\"{}\"\nport={port}\nbind-address=127.0.0.1\n{socket}{}!include {}\n",
        slashes(datadir),
        sql.ini_extra,
        slashes(&custom_ini_path(sql, datadir))
    )
}

/// `data/mysql-<ver>.sock`, or a short path in the runtime dir when that would pass the
/// ~104-byte limit of a unix socket path (macOS: `~/Library/Application Support/...`).
pub fn socket_path(datadir: &Path) -> PathBuf {
    let name = format!("{}.sock", datadir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
    let beside = datadir.with_file_name(&name);
    if beside.as_os_str().len() < 100 {
        beside
    } else {
        super::platform::runtime_dir().join(format!("glint-{name}"))
    }
}

/// `data\my-<ver>.custom.ini`, never rewritten by glint.
pub fn custom_ini_path(sql: &Sql, datadir: &Path) -> PathBuf {
    let ini = ini_path(sql, datadir);
    ini.with_extension("custom.ini")
}

/// Writes the ini, creating an empty custom ini first: `!include` of a missing file fails.
pub fn write_ini(sql: &Sql, datadir: &Path, port: u16) -> Result<PathBuf, String> {
    let ini = ini_path(sql, datadir);
    if let Some(parent) = ini.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Could not create {}: {e}", parent.display()))?;
    }
    let custom = custom_ini_path(sql, datadir);
    if !custom.is_file() {
        fs::write(&custom, "# Your server settings; glint never rewrites this file.\n[mysqld]\n")
            .map_err(|e| format!("Could not write {}: {e}", custom.display()))?;
    }
    fs::write(&ini, my_ini(sql, datadir, port)).map_err(|e| format!("Could not write {}: {e}", ini.display()))?;
    Ok(ini)
}

/// `data\mysql-<ver>` -> `data\my-<ver>.ini`; `data\mariadb-<ver>` -> `data\mariadb-<ver>.ini`.
pub fn ini_path(sql: &Sql, datadir: &Path) -> PathBuf {
    let name = datadir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let ver = name.split_once('-').map_or(name.as_str(), |(_, ver)| ver);
    datadir.with_file_name(format!("{}-{ver}.ini", sql.ini_stem))
}

/// Writes the ini, then creates the data directory (`mysqld --initialize-insecure`,
/// `mariadb-install-db`). `--defaults-file` keeps mysqld from reading a stray `my.ini`.
pub fn init(sql: &Sql, server_dir: &Path, datadir: &Path, port: u16) -> Result<PathBuf, String> {
    if fs::read_dir(datadir).map(|mut d| d.next().is_some()).unwrap_or(false) {
        return Err(format!("{} is not empty", datadir.display()));
    }
    // Linux tarballs need libaio/libnuma from the system: say which package, not a loader error.
    super::platform::check_sql_libs(&resolve(server_dir, sql.server))?;
    let ini = write_ini(sql, datadir, port)?;
    let (exe, args) = sql.init;
    let mut cmd = Command::new(resolve(server_dir, exe));
    for arg in args {
        cmd.arg(arg.replace("{ini}", &ini.to_string_lossy()).replace("{data}", &datadir.to_string_lossy()));
    }
    let out = run_hidden(&mut cmd)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Could not run {exe}: {e}"))?;
    check(out, exe)?;
    Ok(ini)
}

/// The command `Supervisor::start` runs; `--console` sends the error log to its log file.
pub fn start_command(sql: &Sql, server_dir: &Path, ini: &Path) -> Command {
    let mut cmd = Command::new(resolve(server_dir, sql.server));
    run_hidden(&mut cmd)
        .arg(format!("--defaults-file={}", ini.display()))
        .arg("--console");
    cmd
}

/// Validates the ini without starting the server.
pub fn check_command(sql: &Sql, server_dir: &Path, ini: &Path) -> Command {
    let mut cmd = Command::new(resolve(server_dir, sql.server));
    cmd.arg(format!("--defaults-file={}", ini.display())).args(sql.check);
    cmd
}

pub fn sql_quote(s: &str) -> String {
    format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"))
}

// shortcut: not a CSPRNG; it only guards a SHUTDOWN-only local account, upgrade if it ever guards data.
fn random_hex32() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    (0..2u8)
        .map(|i| {
            let mut h = RandomState::new().build_hasher();
            h.write_u128(nanos);
            h.write_u32(std::process::id());
            h.write_u8(i);
            format!("{:016x}", h.finish())
        })
        .collect()
}

/// Sets the root password (sent on stdin, never stored) and creates `glint_shutdown`,
/// whose credentials go to `shutdown_cnf` for `graceful_stop`. Run once, right after `init` + start.
pub fn secure(sql: &Sql, server_dir: &Path, port: u16, root_pw: &str, shutdown_cnf: &Path) -> Result<(), String> {
    let shutdown_pw = random_hex32();
    let statements = format!(
        "ALTER USER 'root'@'localhost' IDENTIFIED BY {};\n\
         CREATE USER 'glint_shutdown'@'localhost' IDENTIFIED BY '{shutdown_pw}';\n\
         GRANT SHUTDOWN ON *.* TO 'glint_shutdown'@'localhost';\n",
        sql_quote(root_pw)
    );
    let mut cmd = Command::new(resolve(server_dir, sql.client));
    let mut child = run_hidden(&mut cmd)
        .args(["--no-defaults", "-uroot", "-h127.0.0.1"])
        .args(sql.client_nopw)
        .arg(format!("-P{port}"))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Could not run {}: {e}", sql.client))?;
    let written = child.stdin.take().map(|mut stdin| stdin.write_all(statements.as_bytes()));
    let out = child.wait_with_output().map_err(|e| format!("{} failed: {e}", sql.client))?;
    check(out, sql.client)?;
    if let Some(Err(e)) = written {
        return Err(format!("Could not send SQL to {}: {e}", sql.client));
    }
    if let Some(parent) = shutdown_cnf.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Could not create {}: {e}", parent.display()))?;
    }
    let cnf = format!("[client]\nuser=glint_shutdown\npassword={shutdown_pw}\nhost=127.0.0.1\nport={port}\n");
    fs::write(shutdown_cnf, cnf).map_err(|e| format!("Could not write {}: {e}", shutdown_cnf.display()))
}

/// `mysqladmin shutdown` as `glint_shutdown`; `--defaults-file` so no other option file leaks in.
pub fn graceful_stop(sql: &Sql, server_dir: &Path, shutdown_cnf: &Path) -> Result<(), String> {
    let mut cmd = Command::new(resolve(server_dir, sql.admin));
    let out = run_hidden(&mut cmd)
        .arg(format!("--defaults-file={}", shutdown_cnf.display()))
        .arg("shutdown")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Could not run {}: {e}", sql.admin))?;
    check(out, "shutdown").map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::super::engines;
    use super::super::paths::Kind;
    use super::*;

    #[test]
    fn quote() {
        assert_eq!(sql_quote("a'b\\c"), "'a\\'b\\\\c'");
    }

    // Windows paths and .cmd output: `\` is not a separator elsewhere.
    #[cfg(windows)]
    #[test]
    fn ini_contents() {
        let sql = engines::sql(Kind::Mysql).unwrap();
        let ini = my_ini(sql, Path::new("D:\\My Data\\mysql-8.4.3"), 3307);
        assert!(ini.starts_with("[mysqld]\n"));
        assert!(ini.contains("datadir=\"D:/My Data/mysql-8.4.3\""));
        assert!(ini.contains("port=3307"));
        assert!(ini.contains("bind-address=127.0.0.1"));
        assert!(ini.contains("mysqlx=OFF"));
        assert!(ini_path(sql, Path::new("D:\\g\\data\\mysql-8.4.3")).ends_with("data\\my-8.4.3.ini"));
        assert!(ini.ends_with("!include D:/My Data/my-8.4.3.custom.ini\n"), "{ini}");
    }

    #[test]
    fn unix_ini_has_own_socket() {
        let sql = engines::sql(Kind::Mysql).unwrap();
        let ini = my_ini_for(sql, Path::new("/home/u/.local/share/glint/data/mysql-8.4.13.1"), 3306, true);
        assert!(ini.contains("socket=\"/home/u/.local/share/glint/data/mysql-8.4.13.1.sock\"\n"), "{ini}");
        assert!(ini.contains("bind-address=127.0.0.1\n") && ini.contains("port=3306\n"), "{ini}");
        assert!(!my_ini_for(sql, Path::new("/x/mysql-8.4.3"), 3306, false).contains("socket="));
        let long = Path::new("/Users/someone-with-a-long-name/Library/Application Support/glint/data/deeper/still/mysql-8.4.13.1");
        let sock = socket_path(long);
        assert!(sock.as_os_str().len() < long.as_os_str().len() && sock.ends_with("glint-mysql-8.4.13.1.sock"), "{}", sock.display());
    }

    // Windows paths and .cmd output: `\` is not a separator elsewhere.
    #[cfg(windows)]
    #[test]
    fn mariadb_ini() {
        let sql = engines::sql(Kind::Mariadb).unwrap();
        let ini = my_ini(sql, Path::new("D:\\g\\data\\mariadb-11.8.10"), 3307);
        assert!(!ini.contains("mysqlx"), "{ini}");
        assert!(ini.contains("bind-address=127.0.0.1\n!include D:/g/data/mariadb-11.8.10.custom.ini\n"), "{ini}");
        assert!(ini_path(sql, Path::new("D:\\g\\data\\mariadb-11.8.10")).ends_with("data\\mariadb-11.8.10.ini"));
    }

    #[test]
    fn random_is_hex32() {
        let a = random_hex32();
        assert_eq!(a.len(), 32);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, random_hex32());
    }
}
