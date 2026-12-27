//! Everything that differs between Windows, Linux and macOS, behind one small API: process
//! groups and signals, hashing, archives, elevation, terminals, CA trust, file dialogs and
//! the system Apache. Pure helpers (argument and script builders, output parsers) take the
//! OS as a parameter so they are unit-tested on every host.

// Those helpers for the other OSes are compiled (and tested) everywhere, so on any one
// target some of them are unused by design.
#![allow(dead_code)]

use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub fn default_data_root() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Some(base) = std::env::var_os("LOCALAPPDATA") {
            return PathBuf::from(base).join("glint");
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join("Library").join("Application Support").join("glint");
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Some(base) = std::env::var_os("XDG_DATA_HOME") {
            if !base.is_empty() {
                return PathBuf::from(base).join("glint");
            }
        }
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(".local").join("share").join("glint");
        }
    }
    PathBuf::from(".glint")
}

/// `php` -> `php.exe` on Windows, `php` elsewhere.
pub fn exe(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

/// Windows: no console window. Elsewhere nothing (kept for helpers that are not services).
pub fn run_hidden(cmd: &mut Command) -> &mut Command {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = cmd;
    }
    cmd
}

/// For a service: no console window on Windows; on Unix its own process group, so
/// `kill_tree` reaches the workers (php-fpm, httpd children) too.
pub fn spawn_prep(cmd: &mut Command) -> &mut Command {
    run_hidden(cmd);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd
}

fn quiet(cmd: &mut Command) -> &mut Command {
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
}

/// An executable on PATH (or the absolute path itself when it exists).
pub fn which(name: &str) -> Option<PathBuf> {
    let direct = Path::new(name);
    if direct.is_absolute() {
        return direct.is_file().then(|| direct.to_path_buf());
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .flat_map(|dir| [dir.join(name), dir.join(exe(name))])
        .find(|p| p.is_file())
}

/// Quotes one word for `sh`: `'it'\''s'`.
pub fn sh_quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''"))
}

/// Escapes text for an AppleScript string literal.
pub fn applescript_quote(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

// ---- processes -----------------------------------------------------------------------------

/// Stops `pid` and everything it started. Windows: `taskkill /T` (`/F` when `force`).
/// Unix: SIGTERM (SIGKILL when `force`) to the process group, else to the pid itself.
pub fn kill_tree(pid: u32, force: bool) {
    #[cfg(windows)]
    {
        let mut cmd = Command::new("taskkill");
        run_hidden(&mut cmd).arg("/PID").arg(pid.to_string()).arg("/T");
        if force {
            cmd.arg("/F");
        }
        let _ = quiet(&mut cmd).status();
    }
    #[cfg(unix)]
    {
        if !signal(&format!("-{pid}"), force) {
            signal(&pid.to_string(), force);
        }
    }
}

/// Unix: SIGKILL to what is left of a process group whose leader has exited (workers that
/// outlived it). Only the group: the leader's pid may already belong to another process.
pub fn kill_group(pid: u32) {
    #[cfg(unix)]
    {
        signal(&format!("-{pid}"), true);
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
    }
}

#[cfg(unix)]
fn signal(target: &str, force: bool) -> bool {
    let sig = if force { "-KILL" } else { "-TERM" };
    quiet(Command::new("kill").args([sig, "--", target]))
        .status()
        .is_ok_and(|s| s.success())
}

/// Is `pid` a running (not zombie) process, of any user?
pub fn process_alive(pid: u32) -> bool {
    #[cfg(windows)]
    {
        let mut cmd = Command::new("tasklist");
        let out = run_hidden(&mut cmd)
            .arg("/FI")
            .arg(format!("PID eq {pid}"))
            .args(["/NH", "/FO", "CSV"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
        matches!(out, Ok(out) if tasklist_name(&String::from_utf8_lossy(&out.stdout)).is_some())
    }
    #[cfg(target_os = "linux")]
    {
        match fs::read_to_string(format!("/proc/{pid}/stat")) {
            Ok(stat) => !matches!(stat_state(&stat), Some('Z' | 'X') | None),
            Err(_) => false,
        }
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        let out = Command::new("ps").args(["-o", "stat=", "-p", &pid.to_string()]).stdin(Stdio::null()).stderr(Stdio::null()).output();
        matches!(out, Ok(out) if { let s = String::from_utf8_lossy(&out.stdout); let s = s.trim(); !s.is_empty() && !s.starts_with('Z') })
    }
}

/// The executable name of `pid` (`mysqld`, `mysqld.exe`), `None` when it is not running.
pub fn process_name(pid: u32) -> Option<String> {
    #[cfg(windows)]
    {
        let mut cmd = Command::new("tasklist");
        let out = run_hidden(&mut cmd)
            .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        tasklist_name(&String::from_utf8_lossy(&out.stdout))
    }
    #[cfg(target_os = "linux")]
    {
        if !process_alive(pid) {
            return None;
        }
        let name = fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
        Some(name.trim().to_string()).filter(|n| !n.is_empty())
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        let out = Command::new("ps").args(["-o", "comm=", "-p", &pid.to_string()]).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
        let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let name = Path::new(&text).file_name()?.to_string_lossy().into_owned();
        (!name.is_empty()).then_some(name)
    }
}

/// First field of `tasklist /FO CSV /NH` (`"mysqld.exe","1234",...`); `None` for "INFO: No tasks".
pub fn tasklist_name(csv: &str) -> Option<String> {
    let line = csv.lines().map(str::trim).find(|l| l.starts_with('"'))?;
    let name = line[1..].split('"').next()?;
    (!name.is_empty()).then(|| name.to_string())
}

/// State letter of `/proc/<pid>/stat` (`R`, `S`, `Z`, ...); the name in parentheses may hold spaces.
pub fn stat_state(stat: &str) -> Option<char> {
    stat.rsplit_once(')')?.1.trim_start().chars().next()
}

// ---- hashing and archives --------------------------------------------------------------------

/// SHA-256 of a file through the system tool: certutil, sha256sum, shasum, or openssl.
pub fn sha256(file: &Path) -> Result<String, String> {
    let f = file.as_os_str();
    let tries: Vec<(&str, Vec<&OsStr>)> = if cfg!(windows) {
        vec![("certutil", vec!["-hashfile".as_ref(), f, "SHA256".as_ref()])]
    } else {
        vec![
            ("sha256sum", vec![f]),
            ("shasum", vec!["-a".as_ref(), "256".as_ref(), f]),
            ("openssl", vec!["dgst".as_ref(), "-sha256".as_ref(), f]),
        ]
    };
    let mut last = String::from("no SHA-256 tool found (sha256sum, shasum or openssl)");
    for (tool, args) in tries {
        let mut cmd = Command::new(tool);
        let out = match run_hidden(&mut cmd).args(&args).stdin(Stdio::null()).stderr(Stdio::null()).output() {
            Ok(out) => out,
            Err(e) => {
                last = format!("Could not run {tool}: {e}");
                continue;
            }
        };
        if let Some(hex) = sha_from_output(&String::from_utf8_lossy(&out.stdout)) {
            return Ok(hex);
        }
        last = format!("Could not parse {tool} output");
    }
    Err(last)
}

/// The first 64-hex-digit value in a hash tool's output: a whole line once spaces are removed
/// (certutil prints byte pairs) or any token (`sha256sum`, `shasum`, `openssl dgst`).
pub fn sha_from_output(output: &str) -> Option<String> {
    let is_hex = |s: &str| s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit());
    for line in output.lines() {
        let joined: String = line.chars().filter(|c| !c.is_whitespace()).collect();
        if is_hex(&joined) {
            return Some(joined.to_ascii_lowercase());
        }
        if let Some(token) = line.split(|c: char| c.is_whitespace() || c == '=' || c == '*').find(|t| is_hex(t)) {
            return Some(token.to_ascii_lowercase());
        }
    }
    None
}

const TAR_EXTS: [&str; 6] = [".tar.gz", ".tgz", ".tar.xz", ".txz", ".tar.bz2", ".tar"];
const ZIP_EXTS: [&str; 2] = [".zip", ".nupkg"];

/// Does glint unpack this file (rather than copy it as-is)?
pub fn is_archive(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    TAR_EXTS.iter().chain(ZIP_EXTS.iter()).any(|ext| lower.ends_with(ext))
}

/// The command (program first) that unpacks `file` into `dest` on `os`. Windows and macOS
/// `tar` is bsdtar and reads zip too; GNU tar does not, so Linux uses unzip/bsdtar/python3.
pub fn extract_argv(file: &Path, dest: &Path, os: &str, has: &dyn Fn(&str) -> bool) -> Result<Vec<OsString>, String> {
    let name = file.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let words = |list: &[&OsStr]| list.iter().map(|w| w.to_os_string()).collect::<Vec<_>>();
    let tar = || words(&["tar".as_ref(), "-xf".as_ref(), file.as_os_str(), "-C".as_ref(), dest.as_os_str()]);
    if ZIP_EXTS.iter().any(|ext| name.ends_with(ext)) {
        if os != "linux" {
            return Ok(tar());
        }
        if has("unzip") {
            return Ok(words(&["unzip".as_ref(), "-q".as_ref(), "-o".as_ref(), file.as_os_str(), "-d".as_ref(), dest.as_os_str()]));
        }
        if has("bsdtar") {
            return Ok(words(&["bsdtar".as_ref(), "-xf".as_ref(), file.as_os_str(), "-C".as_ref(), dest.as_os_str()]));
        }
        if has("python3") {
            return Ok(words(&["python3".as_ref(), "-m".as_ref(), "zipfile".as_ref(), "-e".as_ref(), file.as_os_str(), dest.as_os_str()]));
        }
        return Err(format!("Unpacking .zip needs unzip: {}", install_hint(Pkg::Unzip)));
    }
    if TAR_EXTS.iter().any(|ext| name.ends_with(ext)) {
        if os == "linux" && (name.ends_with(".xz") || name.ends_with(".txz")) && !has("xz") {
            return Err(format!("Unpacking .tar.xz needs xz: {}", install_hint(Pkg::Xz)));
        }
        return Ok(tar());
    }
    Err(format!("{name} is not an archive glint can unpack"))
}

/// `extract_argv` for this machine, as a ready `Command` (no window on Windows).
pub fn extract(file: &Path, dest: &Path) -> Result<Command, String> {
    let argv = extract_argv(file, dest, std::env::consts::OS, &|tool| which(tool).is_some())?;
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..]);
    run_hidden(&mut cmd);
    Ok(cmd)
}

/// Unix: mode 755. Windows: nothing.
pub fn make_executable(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o755));
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

/// Points `link` at `target` (a symlink on Unix; a copy of a file on Windows, which glint
/// never needs there).
pub fn link(target: &Path, link: &Path) -> Result<(), String> {
    let _ = fs::remove_file(link);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).map_err(|e| format!("Could not link {} -> {}: {e}", link.display(), target.display()))
    }
    #[cfg(not(unix))]
    {
        fs::copy(target, link).map(|_| ()).map_err(|e| format!("Could not copy {}: {e}", target.display()))
    }
}

/// `$XDG_RUNTIME_DIR` when set, else the temp dir. Short, user-owned (not sticky `/tmp`), so
/// files a root helper writes there can be removed again.
pub fn runtime_dir() -> PathBuf {
    match std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => std::env::temp_dir(),
    }
}

/// Free bytes on the volume that holds `path`; `None` when it cannot be read.
pub fn free_space(path: &Path) -> Option<u64> {
    #[cfg(target_os = "windows")]
    {
        let out = run_hidden(Command::new("powershell").args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "[System.IO.DriveInfo]::new([System.IO.Path]::GetPathRoot($env:GLINT_SPACE_PATH)).AvailableFreeSpace",
        ]))
        .env("GLINT_SPACE_PATH", path)
        .stdin(Stdio::null())
        .output()
        .ok()?;
        String::from_utf8_lossy(&out.stdout).trim().parse().ok()
    }
    #[cfg(not(target_os = "windows"))]
    {
        let out = Command::new("df").arg("-Pk").arg(path).output().ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        let kb: u64 = text.lines().nth(1)?.split_whitespace().nth(3)?.parse().ok()?;
        Some(kb * 1024)
    }
}

// ---- distro packages ------------------------------------------------------------------------

/// Something glint needs from the system and never installs itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pkg {
    Apache,
    Nginx,
    Redis,
    Memcached,
    /// `certutil`, for browser (NSS) trust.
    Nss,
    /// `libaio.so.1` and `libnuma.so.1` for the MySQL tarball.
    MysqlLibs,
    Unzip,
    Xz,
    /// zenity, for file dialogs.
    Dialog,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Apt,
    Dnf,
    Pacman,
    Zypper,
    Brew,
    Unknown,
}

/// The package manager from `/etc/os-release` (`ID` and `ID_LIKE`); `Brew` on macOS.
pub fn family(os: &str, os_release: &str) -> Family {
    if os == "macos" {
        return Family::Brew;
    }
    let mut ids = String::new();
    for line in os_release.lines() {
        if let Some(v) = line.strip_prefix("ID=").or_else(|| line.strip_prefix("ID_LIKE=")) {
            ids.push(' ');
            ids.push_str(&v.trim_matches(|c| c == '"' || c == '\'').to_ascii_lowercase());
        }
    }
    let has = |names: &[&str]| ids.split_whitespace().any(|id| names.iter().any(|n| id == *n || id.starts_with(&format!("{n}-"))));
    if has(&["debian", "ubuntu", "linuxmint", "pop", "elementary", "raspbian", "kali"]) {
        Family::Apt
    } else if has(&["fedora", "rhel", "centos", "rocky", "almalinux", "ol", "amzn"]) {
        Family::Dnf
    } else if has(&["arch", "manjaro", "endeavouros", "cachyos"]) {
        Family::Pacman
    } else if has(&["opensuse", "suse", "sles", "opensuse-leap", "opensuse-tumbleweed"]) {
        Family::Zypper
    } else {
        Family::Unknown
    }
}

/// The exact one-time command the user runs (glint never runs sudo itself).
pub fn install_command(pkg: Pkg, family: Family) -> String {
    let (apt, dnf, pacman, zypper, brew) = match pkg {
        Pkg::Apache => ("apache2", "httpd mod_ssl", "apache", "apache2", "httpd"),
        Pkg::Nginx => ("nginx", "nginx", "nginx", "nginx", "nginx"),
        Pkg::Redis => ("redis-server", "redis", "redis", "redis", "redis"),
        Pkg::Memcached => ("memcached", "memcached", "memcached", "memcached", "memcached"),
        Pkg::Nss => ("libnss3-tools", "nss-tools", "nss", "mozilla-nss-tools", "nss"),
        Pkg::MysqlLibs => ("libaio1t64 libnuma1", "libaio numactl-libs", "libaio numactl", "libaio1 libnuma1", ""),
        Pkg::Unzip => ("unzip", "unzip", "unzip", "unzip", ""),
        Pkg::Xz => ("xz-utils", "xz", "xz", "xz", "xz"),
        Pkg::Dialog => ("zenity", "zenity", "zenity", "zenity", ""),
    };
    let apt_line = match pkg {
        // The distro starts its own service on the default port; glint runs its own instance instead.
        Pkg::Apache | Pkg::Nginx | Pkg::Redis | Pkg::Memcached => format!("sudo apt install {apt} && sudo systemctl disable --now {apt}"),
        // Ubuntu 24.04+/Debian 13 renamed libaio1 to libaio1t64.
        Pkg::MysqlLibs => String::from("sudo apt install libaio1t64 libnuma1 || sudo apt install libaio1 libnuma1"),
        _ => format!("sudo apt install {apt}"),
    };
    match family {
        Family::Apt => apt_line,
        Family::Dnf => format!("sudo dnf install {dnf}"),
        Family::Pacman => format!("sudo pacman -S {pacman}"),
        Family::Zypper => format!("sudo zypper install {zypper}"),
        Family::Brew if brew.is_empty() => String::from("nothing to install on macOS"),
        Family::Brew => format!("brew install {brew}"),
        Family::Unknown => format!("{apt_line}  (Fedora: sudo dnf install {dnf}; Arch: sudo pacman -S {pacman}; openSUSE: sudo zypper install {zypper})"),
    }
}

/// `install_command` for this machine.
pub fn install_hint(pkg: Pkg) -> String {
    let release = fs::read_to_string("/etc/os-release").unwrap_or_default();
    format!("run `{}`", install_command(pkg, family(std::env::consts::OS, &release)))
}

// ---- system Apache (Linux, macOS) -------------------------------------------------------------

/// An Apache httpd that is already installed, run by glint as the user with its own config.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemApache {
    pub httpd: PathBuf,
    pub modules: PathBuf,
    pub version: String,
}

/// Where distros and Homebrew put httpd. macOS prefers Homebrew (newer, chosen by the user).
pub fn httpd_candidates(os: &str) -> &'static [&'static str] {
    if os == "macos" {
        &["/opt/homebrew/bin/httpd", "/usr/local/bin/httpd", "/usr/sbin/httpd"]
    } else {
        &["/usr/sbin/apache2", "/usr/sbin/httpd", "/usr/bin/httpd", "/usr/local/apache2/bin/httpd", "/usr/local/bin/httpd"]
    }
}

/// Module dirs to try for a binary (its resolved path: Homebrew's lives in a Cellar).
pub fn module_dir_candidates(httpd: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(prefix) = httpd.parent().and_then(Path::parent) {
        out.push(prefix.join("lib").join("httpd").join("modules"));
        out.push(prefix.join("modules"));
        out.push(prefix.join("libexec").join("apache2"));
        out.push(prefix.join("lib").join("apache2").join("modules"));
    }
    for dir in [
        "/usr/lib/apache2/modules",
        "/usr/lib64/httpd/modules",
        "/usr/lib/httpd/modules",
        "/usr/lib64/apache2",
        "/usr/lib/apache2",
        "/usr/libexec/apache2",
    ] {
        out.push(PathBuf::from(dir));
    }
    out
}

/// `Server version: Apache/2.4.58 (Ubuntu)` -> `2.4.58`.
pub fn apache_version(text: &str) -> Option<String> {
    version_after(text, "Apache/")
}

/// The dotted version right after `marker`: `nginx version: nginx/1.24.0 (Ubuntu)` and
/// `nginx/` give `1.24.0`.
pub fn version_after(text: &str, marker: &str) -> Option<String> {
    let rest = &text[text.find(marker)? + marker.len()..];
    let ver: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    let ver = ver.trim_end_matches('.');
    (ver.split('.').count() >= 2).then(|| ver.to_string())
}

/// A server the distro or Homebrew installed, which glint runs as the user with its own config.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemProgram {
    pub path: PathBuf,
    pub version: String,
}

/// `name` on PATH or in the usual bin dirs (`/usr/sbin` is not on every user's PATH), when
/// running it with `arg` prints a version after `marker`.
pub fn system_program(name: &str, arg: &str, marker: &str) -> Option<SystemProgram> {
    if cfg!(windows) {
        return None;
    }
    let mut bins: Vec<PathBuf> = which(name).into_iter().collect();
    bins.extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/local/sbin", "/usr/sbin", "/usr/bin"].iter().map(|dir| Path::new(dir).join(name)));
    for path in bins.into_iter().filter(|p| p.is_file()) {
        let Ok(out) = Command::new(&path).arg(arg).stdin(Stdio::null()).output() else { continue };
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        if let Some(version) = version_after(&text, marker) {
            return Some(SystemProgram { path, version });
        }
    }
    None
}

/// The first installed httpd with a module dir holding `mod_proxy_fcgi.so`.
pub fn system_apache() -> Option<SystemApache> {
    if cfg!(windows) {
        return None;
    }
    let mut bins: Vec<PathBuf> = httpd_candidates(std::env::consts::OS).iter().map(PathBuf::from).collect();
    bins.extend(["apache2", "httpd"].iter().filter_map(|n| which(n)));
    for httpd in bins.into_iter().filter(|p| p.is_file()) {
        let real = fs::canonicalize(&httpd).unwrap_or_else(|_| httpd.clone());
        let Some(modules) = module_dir_candidates(&real).into_iter().find(|d| d.join("mod_proxy_fcgi.so").is_file()) else {
            continue;
        };
        let Ok(out) = Command::new(&httpd).arg("-v").stdin(Stdio::null()).output() else { continue };
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        if let Some(version) = apache_version(&text) {
            return Some(SystemApache { httpd, modules, version });
        }
    }
    None
}

// ---- MySQL system libraries (Linux) -----------------------------------------------------------

/// Libraries `ldd` reports as `not found`.
pub fn missing_libs(ldd: &str) -> Vec<String> {
    ldd.lines()
        .filter(|l| l.contains("not found"))
        .filter_map(|l| l.split("=>").next())
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

/// Linux: `mysqld` needs `libaio.so.1` and `libnuma.so.1`. Ubuntu 24.04+/Debian 13 ship only
/// `libaio.so.1t64`; glint links it into the install's own `lib/private` (on its RUNPATH),
/// which needs no root. Anything else missing is an error naming the install command.
pub fn check_sql_libs(server: &Path) -> Result<(), String> {
    if std::env::consts::OS != "linux" || !server.is_file() {
        return Ok(());
    }
    let ldd = |p: &Path| {
        Command::new("ldd").arg(p).stdin(Stdio::null()).stderr(Stdio::null()).output().map(|o| missing_libs(&String::from_utf8_lossy(&o.stdout)))
    };
    let Ok(mut missing) = ldd(server) else {
        return Ok(());
    };
    if missing.iter().any(|l| l == "libaio.so.1") {
        let t64 = [
            "/usr/lib/x86_64-linux-gnu",
            "/usr/lib/aarch64-linux-gnu",
            "/lib/x86_64-linux-gnu",
            "/lib/aarch64-linux-gnu",
            "/usr/lib64",
            "/usr/lib",
        ]
        .iter()
        .map(|d| Path::new(d).join("libaio.so.1t64"))
        .find(|p| p.is_file());
        if let (Some(t64), Some(dir)) = (t64, server.parent().and_then(Path::parent)) {
            let private = dir.join("lib").join("private");
            if fs::create_dir_all(&private).is_ok() && link(&t64, &private.join("libaio.so.1")).is_ok() {
                missing = ldd(server).unwrap_or_default();
            }
        }
    }
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!("{} needs {} from the system: {}", server.display(), missing.join(", "), install_hint(Pkg::MysqlLibs)))
    }
}

// ---- hosts file and elevation ---------------------------------------------------------------

pub fn hosts_path() -> Result<PathBuf, String> {
    if cfg!(windows) {
        let root = std::env::var_os("SystemRoot").map(PathBuf::from).ok_or_else(|| String::from("SystemRoot is not set"))?;
        Ok(root.join("System32").join("drivers").join("etc").join("hosts"))
    } else {
        Ok(PathBuf::from("/etc/hosts"))
    }
}

/// The glint binary a root helper should run. An AppImage's own path is inside a FUSE mount
/// root cannot read; `$APPIMAGE` is the file itself.
pub fn self_exe() -> Result<PathBuf, String> {
    if let Some(image) = std::env::var_os("APPIMAGE").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(image));
    }
    std::env::current_exe().map_err(|e| format!("could not find the glint executable: {e}"))
}

/// Can `run_elevated` ask for a password without a terminal?
pub fn can_elevate() -> bool {
    match std::env::consts::OS {
        "linux" => which("pkexec").is_some() || (std::env::var_os("SUDO_ASKPASS").is_some() && which("sudo").is_some()),
        _ => true,
    }
}

/// `sudo '<exe>' '<arg>'...`: what the user runs in a terminal when no prompt is available.
pub fn manual_command(exe: &Path, args: &[&OsStr]) -> String {
    let mut words = vec![String::from("sudo"), sh_quote(&exe.to_string_lossy())];
    words.extend(args.iter().map(|a| sh_quote(&a.to_string_lossy())));
    words.join(" ")
}

/// `do shell script "..." with administrator privileges` for `osascript -e`.
pub fn osascript_admin(exe: &Path, args: &[&OsStr]) -> String {
    let mut words = vec![sh_quote(&exe.to_string_lossy())];
    words.extend(args.iter().map(|a| sh_quote(&a.to_string_lossy())));
    format!("do shell script {} with administrator privileges", applescript_quote(&words.join(" ")))
}

/// Runs `exe args` as administrator after the OS's own password prompt and returns its exit
/// code: UAC (Windows), polkit `pkexec` or `sudo -A` (Linux), the macOS admin dialog.
/// Without any prompt it fails with the exact command to run in a terminal.
pub fn run_elevated(exe: &Path, args: &[&OsStr]) -> Result<i32, String> {
    #[cfg(windows)]
    {
        let ps = |v: &str| format!("'{}'", v.replace('\'', "''"));
        let list: Vec<String> = args.iter().map(|a| ps(&format!("\"{}\"", a.to_string_lossy()))).collect();
        let script = format!(
            "$p = Start-Process -FilePath {} -ArgumentList {} -Verb RunAs -Wait -PassThru; exit $p.ExitCode",
            ps(&exe.to_string_lossy()),
            list.join(",")
        );
        let mut cmd = Command::new("powershell");
        run_hidden(&mut cmd)
            .args(["-NoProfile", "-Command", &script])
            .status()
            .map(|s| s.code().unwrap_or(1))
            .map_err(|e| format!("could not start powershell: {e}"))
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("osascript")
            .arg("-e")
            .arg(osascript_admin(exe, args))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.code().unwrap_or(1))
            .map_err(|e| format!("could not start osascript: {e}"))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let mut cmd = if which("pkexec").is_some() {
            Command::new("pkexec")
        } else if std::env::var_os("SUDO_ASKPASS").is_some() && which("sudo").is_some() {
            let mut c = Command::new("sudo");
            c.arg("-A");
            c
        } else {
            return Err(format!(
                "No graphical password prompt (pkexec) is available. Run this in a terminal: {}",
                manual_command(exe, args)
            ));
        };
        cmd.arg(exe)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.code().unwrap_or(1))
            .map_err(|e| format!("could not start the password prompt: {e}"))
    }
}

// ---- terminal ---------------------------------------------------------------------------------

/// `extra` dirs go in front of PATH, so the terminal finds glint's PHP, Composer and MySQL first.
pub fn prepend_path(existing: &OsStr, extra: &[PathBuf]) -> OsString {
    let mut dirs: Vec<PathBuf> = extra.to_vec();
    dirs.extend(std::env::split_paths(existing));
    std::env::join_paths(dirs).unwrap_or_else(|_| existing.to_os_string())
}

/// The `sh` script a Unix terminal runs: it deletes itself, exports PATH and the variables,
/// enters `cwd` and becomes the user's interactive shell. Terminals that are D-Bus clients
/// (gnome-terminal, kgx, ptyxis) and macOS `open` do not pass glint's environment on, so
/// the script carries it.
pub fn shell_script(cwd: &Path, extra: &[PathBuf], envs: &[(&str, PathBuf)]) -> String {
    let mut out = String::from("#!/bin/sh\nrm -f -- \"$0\"\n");
    if !extra.is_empty() {
        let dirs: Vec<String> = extra.iter().map(|d| sh_quote(&d.to_string_lossy())).collect();
        out.push_str(&format!("PATH={}:\"$PATH\"\nexport PATH\n", dirs.join(":")));
    }
    for (name, value) in envs {
        out.push_str(&format!("{name}={}\nexport {name}\n", sh_quote(&value.to_string_lossy())));
    }
    out.push_str(&format!("cd {} || cd\nexec \"${{SHELL:-/bin/sh}}\" -i\n", sh_quote(&cwd.to_string_lossy())));
    out
}

/// Linux terminals in the order glint tries them (`$GLINT_TERMINAL`/`$TERMINAL` first).
pub const LINUX_TERMINALS: [&str; 12] = [
    "x-terminal-emulator",
    "kgx",
    "ptyxis",
    "gnome-terminal",
    "konsole",
    "xfce4-terminal",
    "kitty",
    "alacritty",
    "wezterm",
    "foot",
    "tilix",
    "xterm",
];

/// Arguments that make `term` run `script` (each terminal spells "run this" differently).
pub fn terminal_argv(term: &str, script: &Path) -> Vec<OsString> {
    let name = Path::new(term).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let s = script.as_os_str().to_os_string();
    let mut argv: Vec<OsString> = vec![term.into()];
    match name.as_str() {
        "gnome-terminal" | "kgx" | "ptyxis" | "tilix" => argv.extend(["--".into(), s]),
        "xfce4-terminal" => argv.extend(["-x".into(), s]),
        "wezterm" => argv.extend(["start".into(), "--".into(), s]),
        "kitty" | "foot" => argv.push(s),
        // x-terminal-emulator (Debian alternatives), konsole, alacritty, xterm, $TERMINAL.
        _ => argv.extend(["-e".into(), s]),
    }
    argv
}

fn script_file(ext: &str) -> PathBuf {
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    std::env::temp_dir().join(format!("glint-shell-{}-{stamp}{ext}", std::process::id()))
}

/// Opens a terminal in `cwd` with `extra` first on PATH and `envs` set.
pub fn open_terminal(cwd: &Path, extra: &[PathBuf], envs: &[(&str, PathBuf)]) -> Result<(), String> {
    let path = prepend_path(&std::env::var_os("PATH").unwrap_or_default(), extra);
    #[cfg(target_os = "windows")]
    {
        Command::new("cmd")
            .env("PATH", &path)
            .envs(envs.iter().map(|(k, v)| (*k, v.as_os_str())))
            .arg("/C")
            .arg("start")
            .arg("cmd")
            .arg("/K")
            .arg("cd")
            .arg("/d")
            .arg(cwd)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Could not launch terminal: {e}"))
    }
    #[cfg(unix)]
    {
        let ext = if cfg!(target_os = "macos") { ".command" } else { "" };
        let script = script_file(ext);
        fs::write(&script, shell_script(cwd, extra, envs)).map_err(|e| format!("Could not write {}: {e}", script.display()))?;
        make_executable(&script);
        #[cfg(target_os = "macos")]
        {
            let app = std::env::var("GLINT_TERMINAL").ok().filter(|a| !a.trim().is_empty()).unwrap_or_else(|| String::from("Terminal"));
            let _ = &path;
            let status = Command::new("open").arg("-a").arg(&app).arg(&script).stdin(Stdio::null()).status();
            match status {
                Ok(s) if s.success() => Ok(()),
                Ok(s) => {
                    let _ = fs::remove_file(&script);
                    Err(format!("open -a {app} failed ({s})"))
                }
                Err(e) => {
                    let _ = fs::remove_file(&script);
                    Err(format!("Could not launch {app}: {e}"))
                }
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let mut terms: Vec<String> = ["GLINT_TERMINAL", "TERMINAL"].iter().filter_map(|v| std::env::var(v).ok()).filter(|t| !t.trim().is_empty()).collect();
            terms.extend(LINUX_TERMINALS.iter().map(|t| t.to_string()));
            for term in terms {
                if which(&term).is_none() {
                    continue;
                }
                let argv = terminal_argv(&term, &script);
                let spawned = Command::new(&argv[0])
                    .args(&argv[1..])
                    .env("PATH", &path)
                    .envs(envs.iter().map(|(k, v)| (*k, v.as_os_str())))
                    .current_dir(cwd)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn();
                if spawned.is_ok() {
                    return Ok(());
                }
            }
            let _ = fs::remove_file(&script);
            Err(format!("No terminal emulator found (tried {}); set $TERMINAL", LINUX_TERMINALS.join(", ")))
        }
    }
}

// ---- local CA trust ---------------------------------------------------------------------------

/// The base64 body of a PEM certificate, without headers or whitespace (for comparing files).
pub fn pem_body(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.starts_with("-----") && !l.is_empty())
        .collect::<Vec<_>>()
        .concat()
}

/// Nicknames from `certutil -L` output (the trust column is cut off).
pub fn nss_nicknames(listing: &str) -> Vec<String> {
    listing
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter(|l| !l.contains("Trust Attributes") && !l.trim_start().starts_with("SSL,S/MIME"))
        .filter_map(|l| {
            let (nick, trust) = l.trim_end().rsplit_once(char::is_whitespace)?;
            trust.contains(',').then(|| nick.trim().to_string())
        })
        .filter(|n| !n.is_empty())
        .collect()
}

#[cfg(all(unix, not(target_os = "macos")))]
fn nssdb() -> Option<String> {
    let home = std::env::var_os("HOME")?;
    Some(format!("sql:{}", Path::new(&home).join(".pki").join("nssdb").display()))
}

/// Chrome creates `~/.pki/nssdb` on its first start; create it when Chrome never ran, so
/// mkcert has a browser store to write to.
#[cfg(all(unix, not(target_os = "macos")))]
fn ensure_nssdb() {
    if let (Some(db), Some(home)) = (nssdb(), std::env::var_os("HOME")) {
        let dir = Path::new(&home).join(".pki").join("nssdb");
        if !dir.join("cert9.db").is_file() {
            let _ = fs::create_dir_all(&dir);
            let _ = quiet(Command::new("certutil").args(["-d", &db, "-N", "--empty-password"])).status();
        }
    }
}

#[cfg(not(all(unix, not(target_os = "macos"))))]
fn ensure_nssdb() {}

/// Linux anchor dirs of the system trust store (Debian, Fedora, Arch, openSUSE).
pub const LINUX_ANCHORS: [&str; 5] = [
    "/usr/local/share/ca-certificates",
    "/etc/pki/ca-trust/source/anchors",
    "/etc/ca-certificates/trust-source/anchors",
    "/usr/share/pki/trust/anchors",
    "/etc/pki/trust/anchors",
];

/// Is the CA in `pem` trusted for the current user? Windows: the CurrentUser Root store.
/// macOS: `security verify-cert`. Linux: the browsers' NSS database or a system anchor.
pub fn ca_trusted(pem: &Path) -> bool {
    #[cfg(windows)]
    {
        // Plain .NET, not the Cert: drive, which is missing when PSModulePath points at PowerShell 7 modules.
        const SCRIPT: &str = "$x = 'System.Security.Cryptography.X509Certificates'; \
            $c = New-Object \"$x.X509Certificate2\" $env:GLINT_CA; \
            $s = New-Object \"$x.X509Store\" 'Root', 'CurrentUser'; $s.Open('ReadOnly'); \
            if ($s.Certificates.Find('FindByThumbprint', $c.Thumbprint, $false).Count) { exit 0 } else { exit 1 }";
        let mut cmd = Command::new("powershell");
        matches!(
            quiet(run_hidden(&mut cmd).args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT]).env("GLINT_CA", pem)).status(),
            Ok(s) if s.success()
        )
    }
    #[cfg(target_os = "macos")]
    {
        matches!(quiet(Command::new("security").arg("verify-cert").arg("-c").arg(pem)).status(), Ok(s) if s.success())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let Ok(text) = fs::read_to_string(pem) else { return false };
        let body = pem_body(&text);
        let in_system = LINUX_ANCHORS.iter().filter_map(|d| fs::read_dir(d).ok()).flatten().flatten().any(|e| {
            fs::read_to_string(e.path()).is_ok_and(|t| pem_body(&t) == body)
        });
        if in_system {
            return true;
        }
        let (Some(_), Some(db)) = (which("certutil"), nssdb()) else { return false };
        let Ok(list) = Command::new("certutil").args(["-d", &db, "-L"]).stdin(Stdio::null()).stderr(Stdio::null()).output() else {
            return false;
        };
        nss_nicknames(&String::from_utf8_lossy(&list.stdout)).iter().filter(|n| n.starts_with("mkcert")).any(|nick| {
            Command::new("certutil")
                .args(["-d", &db, "-L", "-a", "-n", nick])
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
                .is_ok_and(|o| pem_body(&String::from_utf8_lossy(&o.stdout)) == body)
        })
    }
}

/// What the system store still needs on Linux (curl, PHP and other CLI tools read it);
/// glint only prints this, it never runs sudo.
pub fn system_trust_commands(pem: &Path, family: Family) -> String {
    let p = sh_quote(&pem.to_string_lossy());
    match family {
        Family::Apt => format!("sudo cp {p} /usr/local/share/ca-certificates/glint-rootCA.crt && sudo update-ca-certificates"),
        Family::Dnf => format!("sudo cp {p} /etc/pki/ca-trust/source/anchors/glint-rootCA.pem && sudo update-ca-trust"),
        Family::Pacman => format!("sudo trust anchor --store {p}"),
        Family::Zypper => format!("sudo cp {p} /etc/pki/trust/anchors/glint-rootCA.pem && sudo update-ca-certificates"),
        Family::Brew => String::new(),
        Family::Unknown => format!("sudo cp {p} /usr/local/share/ca-certificates/glint-rootCA.crt && sudo update-ca-certificates"),
    }
}

/// Trusts glint's CA for the current user, never with sudo. Windows: `mkcert -install`
/// (Windows asks). macOS: the login keychain (macOS asks). Linux: the browsers' NSS store
/// through `mkcert` with `TRUST_STORES=nss` (needs certutil).
pub fn trust_ca(mkcert: &Path, caroot: &Path) -> Result<(), String> {
    let pem = caroot.join("rootCA.pem");
    let run = |cmd: &mut Command, what: &str| -> Result<(), String> {
        let out = run_hidden(cmd).stdin(Stdio::null()).output().map_err(|e| format!("Could not run {what}: {e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            Err(format!("{what} failed: {}{}", String::from_utf8_lossy(&out.stderr).trim(), String::from_utf8_lossy(&out.stdout).trim()))
        }
    };
    match std::env::consts::OS {
        "windows" => run(Command::new(mkcert).env("CAROOT", caroot).arg("-install"), "mkcert -install"),
        "macos" => {
            if !pem.is_file() {
                // Without arguments mkcert creates the CA (and prints its usage); it installs nothing.
                run(Command::new(mkcert).env("CAROOT", caroot), "mkcert")?;
            }
            let keychain = PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Library/Keychains/login.keychain-db");
            run(
                Command::new("security").args(["add-trusted-cert", "-r", "trustRoot", "-k"]).arg(&keychain).arg(&pem),
                "security add-trusted-cert",
            )
        }
        _ => {
            if which("certutil").is_none() {
                return Err(format!("Trusting the CA in Chrome and Firefox needs certutil: {}", install_hint(Pkg::Nss)));
            }
            ensure_nssdb();
            run(Command::new(mkcert).env("CAROOT", caroot).env("TRUST_STORES", "nss").arg("-install"), "mkcert -install")
        }
    }
}

// ---- file dialogs -----------------------------------------------------------------------------

/// Which dialog: a file with extension filters, a folder, or a file to save.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick<'a> {
    File { title: &'a str, label: &'a str, exts: &'a [&'a str] },
    Folder { title: &'a str },
    /// `start` is the suggested file name.
    Save { title: &'a str },
}

/// The dialog command for zenity / kdialog / osascript (macOS); `start` preselects a folder
/// (the file name for `Save`).
pub fn dialog_argv(tool: &str, pick: Pick, start: &str) -> Vec<String> {
    // No extensions (a program on Linux): any file.
    let patterns = |exts: &[&str]| if exts.is_empty() { String::from("*") } else { exts.iter().map(|e| format!("*.{e}")).collect::<Vec<_>>().join(" ") };
    match (tool, pick) {
        ("zenity", Pick::File { title, label, exts }) => {
            let mut argv = vec![String::from("zenity"), String::from("--file-selection"), format!("--title={title}")];
            if !start.is_empty() {
                argv.push(format!("--filename={}/", start.trim_end_matches('/')));
            }
            argv.push(format!("--file-filter={label} | {}", patterns(exts)));
            argv.push(String::from("--file-filter=All files | *"));
            argv
        }
        ("zenity", Pick::Folder { title }) => {
            let mut argv = vec![String::from("zenity"), String::from("--file-selection"), String::from("--directory"), format!("--title={title}")];
            if !start.is_empty() {
                argv.push(format!("--filename={}/", start.trim_end_matches('/')));
            }
            argv
        }
        ("kdialog", Pick::File { title, label, exts }) => vec![
            String::from("kdialog"),
            format!("--title={title}"),
            String::from("--getopenfilename"),
            if start.is_empty() { String::from(".") } else { start.to_string() },
            format!("{}|{label}", patterns(exts)),
        ],
        ("zenity", Pick::Save { title }) => vec![String::from("zenity"), String::from("--file-selection"), String::from("--save"), format!("--title={title}"), format!("--filename={start}")],
        ("kdialog", Pick::Save { title }) => vec![String::from("kdialog"), format!("--title={title}"), String::from("--getsavefilename"), start.to_string()],
        ("kdialog", Pick::Folder { title }) => vec![
            String::from("kdialog"),
            format!("--title={title}"),
            String::from("--getexistingdirectory"),
            if start.is_empty() { String::from(".") } else { start.to_string() },
        ],
        (_, pick) => {
            let mut script = match pick {
                Pick::File { title, .. } => format!("POSIX path of (choose file with prompt {}", applescript_quote(title)),
                Pick::Folder { title } => format!("POSIX path of (choose folder with prompt {}", applescript_quote(title)),
                Pick::Save { title } => format!("POSIX path of (choose file name with prompt {} default name {}", applescript_quote(title), applescript_quote(start)),
            };
            if !start.is_empty() && !matches!(pick, Pick::Save { .. }) {
                script.push_str(&format!(" default location (POSIX file {})", applescript_quote(start)));
            }
            script.push(')');
            vec![String::from("osascript"), String::from("-e"), script]
        }
    }
}

const ENGINE_EXTS: [&str; 10] = ["zip", "gz", "tgz", "xz", "phar", "exe", "AppImage", "nupkg", "php", "dmg"];

/// Open-file dialog for "Install from file"; `Ok(None)` when cancelled.
pub fn pick_file() -> Result<Option<PathBuf>, String> {
    pick(Pick::File { title: "Install engine from file", label: "Engine archives", exts: &ENGINE_EXTS }, "")
}

/// Folder dialog for the site form's "Browse"; `start` preselects a folder.
pub fn pick_folder(start: &str) -> Result<Option<PathBuf>, String> {
    pick(Pick::Folder { title: "Site folder" }, start)
}

/// A dialog on a worker thread: `pick` blocks until the dialog closes, which on the UI thread
/// would freeze egui.
#[derive(Default)]
pub struct PickJob(Option<std::sync::mpsc::Receiver<Result<Option<PathBuf>, String>>>);

/// A cloned form gets no dialog of its own.
impl Clone for PickJob {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl std::fmt::Debug for PickJob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.busy() { "PickJob(open)" } else { "PickJob" })
    }
}

impl PickJob {
    pub fn busy(&self) -> bool {
        self.0.is_some()
    }

    /// Opens `what` at the folder of the path in `field`.
    pub fn open(&mut self, ctx: &eframe::egui::Context, what: Pick<'static>, field: &str) {
        let start = start_dir(field);
        self.run(ctx, move || pick(what, &start));
    }

    /// Runs `dialog` on a thread and repaints when it returns; ignored while one is open.
    pub fn run(&mut self, ctx: &eframe::egui::Context, dialog: impl FnOnce() -> Result<Option<PathBuf>, String> + Send + 'static) {
        if self.busy() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(dialog());
            ctx.request_repaint();
        });
        self.0 = Some(rx);
    }

    /// The picked path once the dialog closed; `None` while it is open or after a cancel.
    pub fn take(&mut self) -> Option<Result<PathBuf, String>> {
        let got = self.0.as_ref()?.try_recv();
        if got == Err(std::sync::mpsc::TryRecvError::Empty) {
            return None;
        }
        self.0 = None;
        got.ok()?.transpose()
    }
}

/// Where a dialog for `field` starts: the folder itself, else its parent (a file, or a folder
/// not made yet).
pub fn start_dir(field: &str) -> String {
    let path = Path::new(field.trim());
    if path.as_os_str().is_empty() || path.is_dir() {
        return field.trim().to_string();
    }
    path.parent().map(|d| d.display().to_string()).unwrap_or_default()
}

/// Any open-file or folder dialog without extra crates: WinForms through PowerShell,
/// zenity or kdialog on Linux (neither installed: an error, the text field still works),
/// `osascript` on macOS.
pub fn pick(what: Pick, start: &str) -> Result<Option<PathBuf>, String> {
    #[cfg(target_os = "windows")]
    {
        let body = match what {
            Pick::File { title, label, exts } => {
                let pats = exts.iter().map(|e| format!("*.{e}")).collect::<Vec<_>>().join(";");
                format!(
                    "$d = New-Object System.Windows.Forms.OpenFileDialog; $d.Title = '{}'; \
                     $d.InitialDirectory = $env:GLINT_PICK_START; \
                     $d.Filter = '{} ({pats})|{pats}|All files (*.*)|*.*'; \
                     if ($d.ShowDialog($o) -eq 'OK') {{ $d.FileName }}",
                    title.replace('\'', "''"),
                    label.replace('\'', "''")
                )
            }
            Pick::Folder { title } => format!(
                "$d = New-Object System.Windows.Forms.FolderBrowserDialog; \
                 $d.Description = '{}'; $d.SelectedPath = $env:GLINT_PICK_START; \
                 if ($d.ShowDialog($o) -eq 'OK') {{ $d.SelectedPath }}",
                title.replace('\'', "''")
            ),
            Pick::Save { title } => format!(
                "$d = New-Object System.Windows.Forms.SaveFileDialog; \
                 $d.Title = '{}'; $d.FileName = $env:GLINT_PICK_START; \
                 if ($d.ShowDialog($o) -eq 'OK') {{ $d.FileName }}",
                title.replace('\'', "''")
            ),
        };
        let script = format!(
            "Add-Type -AssemblyName System.Windows.Forms; \
             [Console]::OutputEncoding = [Text.Encoding]::UTF8; \
             $o = New-Object System.Windows.Forms.Form -Property @{{TopMost = $true}}; {body}"
        );
        let out = run_hidden(Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-STA", "-Command", &script]))
            .env("GLINT_PICK_START", start)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("Could not open the dialog: {e}"))?;
        let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
        Ok((!path.is_empty()).then(|| PathBuf::from(path)))
    }
    #[cfg(not(target_os = "windows"))]
    {
        let tool = if cfg!(target_os = "macos") {
            "osascript"
        } else if which("zenity").is_some() {
            "zenity"
        } else if which("kdialog").is_some() {
            "kdialog"
        } else {
            return Err(format!("No file dialog available: type the path, or {}", install_hint(Pkg::Dialog)));
        };
        let argv = dialog_argv(tool, what, start);
        let out = Command::new(&argv[0])
            .args(&argv[1..])
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("Could not open the dialog: {e}"))?;
        // Cancel is exit 1 for zenity and kdialog, error -128 for osascript.
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            if out.status.code() == Some(1) && (tool != "osascript" || err.contains("-128")) {
                return Ok(None);
            }
            return Err(format!("{tool} failed: {}", err.trim()));
        }
        let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
        Ok((!path.is_empty()).then(|| PathBuf::from(path)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_quotes() {
        assert_eq!(exe("php"), format!("php{}", std::env::consts::EXE_SUFFIX));
        assert_eq!(sh_quote("it's a b"), r"'it'\''s a b'");
        assert_eq!(applescript_quote(r#"a "b" \c"#), r#""a \"b\" \\c""#);
        assert_eq!(tasklist_name("\"mysqld.exe\",\"1234\",\"Console\",\"1\",\"400 K\"\r\n").as_deref(), Some("mysqld.exe"));
        assert_eq!(tasklist_name("INFO: No tasks are running which match the specified criteria.\r\n"), None);
        assert_eq!(stat_state("1234 (my proc) S 1 1234"), Some('S'));
        assert_eq!(stat_state("99 (a) b) Z 1"), Some('Z'));
    }

    #[test]
    fn sha_outputs() {
        let h = "abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789";
        let certutil = "SHA256 hash of x:\\php.zip:\r\nab cd ef 01 23 45 67 89 ab cd ef 01 23 45 67 89 ab cd ef 01 23 45 67 89 ab cd ef 01 23 45 67 89\r\nCertUtil: -hashfile command completed successfully.\r\n";
        assert_eq!(sha_from_output(certutil).as_deref(), Some(h));
        assert_eq!(sha_from_output(&format!("{}  /tmp/php.tar.gz\n", h.to_uppercase())).as_deref(), Some(h));
        assert_eq!(sha_from_output(&format!("{h} *php.tar.gz\n")).as_deref(), Some(h));
        assert_eq!(sha_from_output(&format!("SHA2-256(/tmp/a b.tgz)= {h}\n")).as_deref(), Some(h));
        assert_eq!(sha_from_output("nothing here"), None);
    }

    #[test]
    fn extract_commands() {
        let all = |_: &str| true;
        let none = |_: &str| false;
        let argv = |f: &str, os: &str, has: &dyn Fn(&str) -> bool| {
            extract_argv(Path::new(f), Path::new("/d"), os, has).map(|v| v.iter().map(|w| w.to_string_lossy().into_owned()).collect::<Vec<_>>())
        };
        assert_eq!(argv("/x/php.zip", "windows", &none).unwrap(), ["tar", "-xf", "/x/php.zip", "-C", "/d"]);
        assert_eq!(argv("/x/a.zip", "macos", &none).unwrap()[0], "tar");
        assert_eq!(argv("/x/a.zip", "linux", &all).unwrap(), ["unzip", "-q", "-o", "/x/a.zip", "-d", "/d"]);
        assert_eq!(argv("/x/a.zip", "linux", &|t: &str| t == "bsdtar").unwrap()[0], "bsdtar");
        assert_eq!(argv("/x/a.zip", "linux", &|t: &str| t == "python3").unwrap()[..4], ["python3", "-m", "zipfile", "-e"]);
        assert!(argv("/x/a.zip", "linux", &none).unwrap_err().contains("unzip"));
        assert_eq!(argv("/x/php-8.4.23-fpm-linux-x86_64.tar.gz", "linux", &none).unwrap(), ["tar", "-xf", "/x/php-8.4.23-fpm-linux-x86_64.tar.gz", "-C", "/d"]);
        assert!(argv("/x/mysql.tar.xz", "linux", &none).unwrap_err().contains("xz"));
        assert_eq!(argv("/x/mysql.tar.xz", "linux", &all).unwrap()[0], "tar");
        assert_eq!(argv("/x/DBX_x64.app.tar.gz", "macos", &none).unwrap()[0], "tar");
        assert!(argv("/x/DBX.AppImage", "linux", &all).is_err());
        assert!(is_archive("x.TAR.XZ") && is_archive("python.3.15.nupkg") && !is_archive("mkcert-v1.4.4-linux-amd64"));
    }

    #[test]
    fn package_hints() {
        let ubuntu = "NAME=\"Ubuntu\"\nID=ubuntu\nID_LIKE=debian\n";
        let fedora = "ID=fedora\n";
        let rocky = "ID=\"rocky\"\nID_LIKE=\"rhel centos fedora\"\n";
        let arch = "ID=arch\n";
        let suse = "ID=\"opensuse-tumbleweed\"\nID_LIKE=\"opensuse suse\"\n";
        assert_eq!(family("linux", ubuntu), Family::Apt);
        assert_eq!(family("linux", fedora), Family::Dnf);
        assert_eq!(family("linux", rocky), Family::Dnf);
        assert_eq!(family("linux", arch), Family::Pacman);
        assert_eq!(family("linux", suse), Family::Zypper);
        assert_eq!(family("linux", "ID=void\n"), Family::Unknown);
        assert_eq!(family("macos", ""), Family::Brew);
        assert_eq!(install_command(Pkg::Apache, Family::Apt), "sudo apt install apache2 && sudo systemctl disable --now apache2");
        assert_eq!(install_command(Pkg::Apache, Family::Dnf), "sudo dnf install httpd mod_ssl");
        assert_eq!(install_command(Pkg::Apache, Family::Pacman), "sudo pacman -S apache");
        assert_eq!(install_command(Pkg::Apache, Family::Zypper), "sudo zypper install apache2");
        assert_eq!(install_command(Pkg::Apache, Family::Brew), "brew install httpd");
        assert_eq!(install_command(Pkg::Nss, Family::Apt), "sudo apt install libnss3-tools");
        assert_eq!(install_command(Pkg::Redis, Family::Apt), "sudo apt install redis-server && sudo systemctl disable --now redis-server");
        assert_eq!(install_command(Pkg::Nginx, Family::Brew), "brew install nginx");
        assert_eq!(install_command(Pkg::Memcached, Family::Dnf), "sudo dnf install memcached");
        assert_eq!(version_after("nginx version: nginx/1.24.0 (Ubuntu)", "nginx/").as_deref(), Some("1.24.0"));
        assert_eq!(version_after("Redis server v=7.0.15 sha=00000000:0 malloc=jemalloc-5.3.0 bits=64", "v=").as_deref(), Some("7.0.15"));
        assert_eq!(version_after("memcached 1.6.24\n", "memcached ").as_deref(), Some("1.6.24"));
        assert_eq!(version_after("memcached: unknown option", "memcached "), None);
        assert!(install_command(Pkg::MysqlLibs, Family::Apt).contains("libaio1t64 libnuma1"));
        assert_eq!(install_command(Pkg::MysqlLibs, Family::Dnf), "sudo dnf install libaio numactl-libs");
        assert!(install_command(Pkg::Apache, Family::Unknown).contains("dnf install httpd"));
        assert!(system_trust_commands(Path::new("/h/ca/rootCA.pem"), Family::Dnf).contains("update-ca-trust"));
    }

    #[test]
    fn apache_detection_parts() {
        assert_eq!(apache_version("Server version: Apache/2.4.58 (Ubuntu)\nServer built: x\n").as_deref(), Some("2.4.58"));
        assert_eq!(apache_version("Server version: Apache/2.4.66 (Unix)").as_deref(), Some("2.4.66"));
        assert_eq!(apache_version("nope"), None);
        assert_eq!(httpd_candidates("linux")[0], "/usr/sbin/apache2");
        assert!(httpd_candidates("macos").contains(&"/usr/sbin/httpd"));
        let dirs = module_dir_candidates(Path::new("/opt/homebrew/Cellar/httpd/2.4.71/bin/httpd"));
        assert_eq!(dirs[0], Path::new("/opt/homebrew/Cellar/httpd/2.4.71/lib/httpd/modules"));
        assert!(dirs.contains(&PathBuf::from("/usr/lib/apache2/modules")) && dirs.contains(&PathBuf::from("/usr/libexec/apache2")));
        assert!(dirs.contains(&PathBuf::from("/usr/lib64/httpd/modules")));
        let ldd = "\tlinux-vdso.so.1 (0x00007ffd)\n\tlibaio.so.1 => not found\n\tlibnuma.so.1 => /lib/x86_64-linux-gnu/libnuma.so.1 (0x7f)\n\tlibfoo.so.2 => not found\n";
        assert_eq!(missing_libs(ldd), ["libaio.so.1", "libfoo.so.2"]);
    }

    #[test]
    fn elevation_commands() {
        let exe = Path::new("/home/a b/glint");
        let args: [&OsStr; 2] = ["--apply-hosts".as_ref(), "/run/user/1000/glint-hosts-1.txt".as_ref()];
        assert_eq!(manual_command(exe, &args), "sudo '/home/a b/glint' '--apply-hosts' '/run/user/1000/glint-hosts-1.txt'");
        assert_eq!(
            osascript_admin(Path::new("/Applications/gl\"int"), &args),
            "do shell script \"'/Applications/gl\\\"int' '--apply-hosts' '/run/user/1000/glint-hosts-1.txt'\" with administrator privileges"
        );
    }

    #[test]
    fn terminal_scripts() {
        let script = shell_script(
            Path::new("/home/u/my site"),
            &[PathBuf::from("/g/apps/php-8.4.23"), PathBuf::from("/g/b'in")],
            &[("JAVA_HOME", PathBuf::from("/g/apps/jdk"))],
        );
        assert!(script.starts_with("#!/bin/sh\nrm -f -- \"$0\"\n"), "{script}");
        assert!(script.contains("PATH='/g/apps/php-8.4.23':'/g/b'\\''in':\"$PATH\"\nexport PATH\n"), "{script}");
        assert!(script.contains("JAVA_HOME='/g/apps/jdk'\nexport JAVA_HOME\n"), "{script}");
        assert!(script.ends_with("cd '/home/u/my site' || cd\nexec \"${SHELL:-/bin/sh}\" -i\n"), "{script}");
        let s = Path::new("/tmp/glint-shell-1");
        let words = |t: &str| terminal_argv(t, s).iter().map(|w| w.to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert_eq!(words("gnome-terminal"), ["gnome-terminal", "--", "/tmp/glint-shell-1"]);
        assert_eq!(words("konsole"), ["konsole", "-e", "/tmp/glint-shell-1"]);
        assert_eq!(words("xfce4-terminal"), ["xfce4-terminal", "-x", "/tmp/glint-shell-1"]);
        assert_eq!(words("/usr/bin/kitty"), ["/usr/bin/kitty", "/tmp/glint-shell-1"]);
        assert_eq!(words("wezterm"), ["wezterm", "start", "--", "/tmp/glint-shell-1"]);
        assert_eq!(words("x-terminal-emulator"), ["x-terminal-emulator", "-e", "/tmp/glint-shell-1"]);
        assert_eq!(words("xterm"), ["xterm", "-e", "/tmp/glint-shell-1"]);
    }

    #[test]
    fn path_prepend() {
        let existing = std::env::join_paths([PathBuf::from("/usr/bin"), PathBuf::from("/x y")]).unwrap();
        let out = prepend_path(&existing, &[PathBuf::from("/g/php-8.3"), PathBuf::from("/g/composer")]);
        let parts: Vec<PathBuf> = std::env::split_paths(&out).collect();
        assert_eq!(parts, [PathBuf::from("/g/php-8.3"), PathBuf::from("/g/composer"), PathBuf::from("/usr/bin"), PathBuf::from("/x y")]);
        assert_eq!(prepend_path(&existing, &[]), existing);
    }

    #[test]
    fn pem_and_nss() {
        let a = "-----BEGIN CERTIFICATE-----\nMIIB\nQUJD\n-----END CERTIFICATE-----\n";
        let b = "-----BEGIN CERTIFICATE-----\r\nMIIBQUJD\r\n-----END CERTIFICATE-----";
        assert_eq!(pem_body(a), pem_body(b));
        let listing = "\nCertificate Nickname                                         Trust Attributes\n                                                             SSL,S/MIME,JAR/XPI\n\nmkcert development CA 1234567890                             C,,  \nDigiCert Global Root                                         CT,C,C\n";
        assert_eq!(nss_nicknames(listing), ["mkcert development CA 1234567890", "DigiCert Global Root"]);
    }

    #[test]
    fn dialogs() {
        let file = Pick::File { title: "Install engine from file", label: "Engine archives", exts: &["zip", "tar.gz"] };
        assert_eq!(
            dialog_argv("zenity", file, "/home/u"),
            [
                "zenity",
                "--file-selection",
                "--title=Install engine from file",
                "--filename=/home/u/",
                "--file-filter=Engine archives | *.zip *.tar.gz",
                "--file-filter=All files | *"
            ]
        );
        assert_eq!(dialog_argv("zenity", Pick::Folder { title: "Site folder" }, "")[..3], ["zenity", "--file-selection", "--directory"]);
        assert_eq!(dialog_argv("kdialog", Pick::Folder { title: "Site folder" }, "/srv")[2..], ["--getexistingdirectory", "/srv"]);
        assert_eq!(dialog_argv("kdialog", file, "")[4], "*.zip *.tar.gz|Engine archives");
        let mac = dialog_argv("osascript", Pick::Folder { title: "Site folder" }, "/Users/a \"b\"");
        assert_eq!(mac[2], "POSIX path of (choose folder with prompt \"Site folder\" default location (POSIX file \"/Users/a \\\"b\\\"\"))");
        assert_eq!(dialog_argv("osascript", file, "")[2], "POSIX path of (choose file with prompt \"Install engine from file\")");
        let save = Pick::Save { title: "Save attachment" };
        assert_eq!(dialog_argv("zenity", save, "a b.pdf")[2..], ["--save", "--title=Save attachment", "--filename=a b.pdf"]);
        assert_eq!(dialog_argv("kdialog", save, "a.pdf")[2..], ["--getsavefilename", "a.pdf"]);
        assert_eq!(dialog_argv("osascript", save, "a.pdf")[2], "POSIX path of (choose file name with prompt \"Save attachment\" default name \"a.pdf\")");
        // A program without an extension (DBX on Linux): any file.
        let program = Pick::File { title: "DBX executable", label: "Programs", exts: &[] };
        assert_eq!(dialog_argv("zenity", program, "/opt")[3..], ["--filename=/opt/", "--file-filter=Programs | *", "--file-filter=All files | *"]);
        assert_eq!(dialog_argv("kdialog", program, "/opt")[3..], ["/opt", "*|Programs"]);
        let dump = Pick::File { title: "Import database dump", label: "SQL dumps", exts: &["sql", "sql.gz", "zip"] };
        assert_eq!(dialog_argv("zenity", dump, "")[3], "--file-filter=SQL dumps | *.sql *.sql.gz *.zip");
    }

    /// A dialog starts in the field's folder, or the parent of a file or of a folder not made yet.
    #[test]
    fn dialog_start_folder() {
        // Without temp_dir's trailing separator.
        let dir: PathBuf = std::env::temp_dir().components().collect();
        let shown = dir.display().to_string();
        assert_eq!(start_dir(&format!(" {shown} ")), shown);
        assert_eq!(start_dir(&dir.join("dump.sql").display().to_string()), shown);
        assert_eq!(start_dir(&dir.join("glint-not-made-yet").display().to_string()), shown);
        assert_eq!(start_dir(""), "");
    }

    /// Browse plumbing with a fake dialog (no window opens): a pick replaces the field, a cancel
    /// or an error leaves it, and a second dialog is ignored while one is open.
    #[test]
    fn browse_fills_the_field() {
        let ctx = eframe::egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let p = crate::ui::theme::Palette::from_settings(&crate::ui::config::Settings::default());
        let what = Pick::Folder { title: "test" };
        let frames = |job: &mut PickJob, field: &mut String| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                let mut got = Ok(false);
                ctx.run_ui(Default::default(), |ui| got = crate::ui::browse(ui, &p, job, what, field)).textures_delta.clear();
                if got != Ok(false) || !job.busy() {
                    return got;
                }
                assert!(std::time::Instant::now() < deadline, "the fake dialog never returned");
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        };
        let mut job = PickJob::default();
        let mut field = String::from("old");
        job.run(&ctx, || {
            std::thread::sleep(std::time::Duration::from_millis(50));
            Ok(Some(PathBuf::from("first")))
        });
        job.run(&ctx, || Ok(Some(PathBuf::from("second"))));
        assert_eq!(frames(&mut job, &mut field), Ok(true));
        assert_eq!(field, "first");
        job.run(&ctx, || Ok(None));
        assert_eq!(frames(&mut job, &mut field), Ok(false));
        job.run(&ctx, || Err(String::from("no dialog")));
        assert_eq!(frames(&mut job, &mut field), Err(String::from("no dialog")));
        assert_eq!(field, "first");
        assert!(!job.busy());
    }
}
