use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;

use super::catalog::{self, builtin, version_cmp, Release};
use super::engines;
use super::paths::{EnvPaths, Kind};
use super::platform::{self, run_hidden};

pub enum JobMsg {
    Progress(String),
    Done(Result<PathBuf, String>),
}

/// Set by the Cancel button; the worker kills curl or tar and removes what it wrote.
pub type Cancel = Arc<AtomicBool>;

#[cfg(test)]
pub fn spawn_install(rel: Release, paths: EnvPaths) -> Receiver<JobMsg> {
    spawn_install_with(rel, paths, Cancel::default())
}

pub fn spawn_install_with(rel: Release, paths: EnvPaths, cancel: Cancel) -> Receiver<JobMsg> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let result = install(&rel, &paths, &tx, &cancel);
        let _ = tx.send(JobMsg::Done(result));
    });
    rx
}

/// "1.87 GB", "41.1 MB".
pub fn human_size(bytes: u64) -> String {
    let mb = bytes as f64 / (1024.0 * 1024.0);
    if mb >= 1024.0 {
        format!("{:.2} GB", mb / 1024.0)
    } else {
        format!("{mb:.1} MB")
    }
}

/// The size a URL announces (`Content-Length` after redirects); `None` when it does not.
pub fn remote_size(url: &str) -> Option<u64> {
    let out = run_hidden(Command::new("curl").args(["-sIL", "--max-time", "30", "-A", "glint", url]))
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    size_from_headers(&String::from_utf8_lossy(&out.stdout))
}

/// The `Content-Length` of the last response in a `curl -IL` header dump, if that one was a 200.
fn size_from_headers(headers: &str) -> Option<u64> {
    let last = headers.split("HTTP/").last()?;
    let status = last.split_whitespace().nth(1)?;
    if status != "200" {
        return None;
    }
    last.lines()
        .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().to_string()))
        .and_then(|v| v.parse().ok())
}

/// Download plus extraction need roughly three times the archive.
pub(super) fn check_space(paths: &EnvPaths, total: Option<u64>) -> Result<(), String> {
    let (Some(total), Some(free)) = (total, super::platform::free_space(&paths.root)) else {
        return Ok(());
    };
    let need = total.saturating_mul(3);
    if free < need {
        return Err(format!(
            "Not enough disk space on the drive of {}: about {} needed (download and extraction), {} free",
            paths.root.display(),
            human_size(need),
            human_size(free)
        ));
    }
    Ok(())
}

/// Runs `cmd` to its end, reporting through `progress` twice a second; kills it on cancel.
pub(super) fn run_cancellable(mut cmd: Command, cancel: &Cancel, mut progress: impl FnMut()) -> Result<std::process::ExitStatus, String> {
    let mut child = cmd.spawn().map_err(|e| format!("Could not run {}: {e}", cmd.get_program().to_string_lossy()))?;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => {}
            Err(e) => return Err(format!("{e}")),
        }
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(String::from(CANCELLED));
        }
        progress();
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}

pub const CANCELLED: &str = "Install cancelled";

/// Every URL an install tries, in order: the release's own, then its mirrors.
pub(super) fn urls(rel: &Release) -> Vec<String> {
    let mut urls = vec![rel.url.clone()];
    urls.extend(rel.mirrors.iter().cloned());
    // windows.php.net moves a release to archives/ as soon as the next patch ships.
    if let Some(name) = rel.url.strip_prefix("https://windows.php.net/downloads/releases/") {
        if !name.starts_with("archives/") {
            urls.push(format!("https://windows.php.net/downloads/releases/archives/{name}"));
        }
    }
    urls
}

fn install(rel: &Release, paths: &EnvPaths, tx: &mpsc::Sender<JobMsg>, cancel: &Cancel) -> Result<PathBuf, String> {
    fs::create_dir_all(paths.downloads())
        .map_err(|e| format!("Could not create {}: {e}", paths.downloads().display()))?;
    fs::create_dir_all(paths.root.join("apps"))
        .map_err(|e| format!("Could not create apps: {e}"))?;
    if rel.kind == Kind::Rust {
        return super::rust::install(rel, paths, tx, cancel);
    }

    // Engines the OS provides (Apache, Nginx, Redis, Memcached on Linux/macOS): link it, nothing to download.
    if rel.url.starts_with(SYSTEM) {
        let _ = tx.send(JobMsg::Progress(String::from("linking the system install")));
        let dest = link_system(rel.kind, &rel.version, paths)?;
        if let Some(post) = engines::get(rel.kind).post {
            post(&dest)?;
        }
        return Ok(dest);
    }

    let _ = tx.send(JobMsg::Progress(String::from("checking size")));
    let urls = urls(rel);
    let total = if rel.url.starts_with("http") { remote_size(&rel.url) } else { None };
    check_space(paths, total)?;

    let file = paths.downloads().join(&rel.file);
    download(&urls, &rel.file, &rel.version, &file, total, paths, tx, cancel)?;

    if let Some(expected) = &rel.sha256 {
        let _ = tx.send(JobMsg::Progress(String::from("verifying")));
        let actual = platform::sha256(&file)?;
        if !actual.eq_ignore_ascii_case(expected.trim()) {
            let _ = fs::remove_file(&file);
            return Err(format!(
                "SHA256 mismatch for {}: expected {expected}, got {actual}",
                rel.file
            ));
        }
    }

    let dest = place(rel.kind, &rel.version, &file, paths, tx, cancel)?;
    // Second archives of the same release (static PHP: the CLI next to php-fpm).
    for url in catalog::parts(rel.kind, &rel.version) {
        let name = url.rsplit('/').next().unwrap_or("part").to_string();
        let _ = tx.send(JobMsg::Progress(format!("downloading {name}")));
        let part_file = paths.downloads().join(&name);
        let size = remote_size(&url);
        download(std::slice::from_ref(&url), &name, &rel.version, &part_file, size, paths, tx, cancel)?;
        merge(&part_file, &dest, cancel)?;
    }
    if let Some(post) = engines::get(rel.kind).post {
        post(&dest)?;
    }
    Ok(dest)
}

/// Downloads the first URL that works into `file`, resuming a kept `<name>.<version>.part`.
#[allow(clippy::too_many_arguments)]
pub(super) fn download(
    urls: &[String],
    name: &str,
    version: &str,
    file: &Path,
    total: Option<u64>,
    paths: &EnvPaths,
    tx: &mpsc::Sender<JobMsg>,
    cancel: &Cancel,
) -> Result<(), String> {
    // The version is part of the name: `mailpit-windows-amd64.zip` is the same for every release,
    // and a kept `.part` must only ever be resumed with the same content.
    let part = paths.downloads().join(format!("{name}.{version}.part"));
    let mut last_err = String::new();
    'urls: for url in urls {
        // First try resumes a kept `.part`; a server without ranges gets a clean second try.
        for resume in [true, false] {
            if !resume {
                let _ = fs::remove_file(&part);
            } else if !part.is_file() {
                continue;
            }
            let mut cmd = Command::new("curl");
            cmd.args(["-fL", "--retry", "2", "--no-progress-meter", "-A", "glint"]);
            if resume {
                cmd.args(["-C", "-"]);
            }
            cmd.arg("-o").arg(&part).arg(url);
            run_hidden(&mut cmd).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
            let status = run_cancellable(cmd, cancel, || {
                let have = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
                let text = match total {
                    Some(total) if total > 0 => format!("downloading {}% of {}", (have.saturating_mul(100) / total).min(100), human_size(total)),
                    _ => format!("downloading {}", human_size(have)),
                };
                let _ = tx.send(JobMsg::Progress(text));
            });
            match status {
                Ok(s) if s.success() => {
                    last_err.clear();
                    break 'urls;
                }
                Ok(s) => last_err = format!("Download failed ({s}): {url}"),
                Err(e) if e == CANCELLED => {
                    let _ = fs::remove_file(&part);
                    return Err(e);
                }
                Err(e) => last_err = e,
            }
        }
    }
    if !last_err.is_empty() {
        // The `.part` stays: the next attempt resumes it.
        return Err(last_err);
    }
    let _ = fs::remove_file(file);
    fs::rename(&part, file).map_err(|e| format!("Could not rename download: {e}"))
}

/// `system:` release URLs: the engine comes from the OS (see `catalog::pinned`).
pub const SYSTEM: &str = "system:";

/// What a `system:` engine links into its install dir: its version and (name inside the
/// dir, target). No portable build of these exists for Linux or macOS.
pub(super) fn system_engine(kind: Kind) -> Option<(String, Vec<(&'static str, PathBuf)>)> {
    match kind {
        Kind::Apache => platform::system_apache().map(|a| (a.version, vec![("bin/httpd", a.httpd), ("modules", a.modules)])),
        Kind::Nginx => {
            let nginx = platform::system_program("nginx", "-v", "nginx/")?;
            // The two files glint's nginx.conf includes: `/etc/nginx` for a distro's
            // `/usr/sbin/nginx`, `<prefix>/etc/nginx` for Homebrew's.
            let prefix = nginx.path.parent()?.parent()?;
            let conf = [Some(prefix), prefix.parent(), Some(Path::new("/"))]
                .into_iter()
                .flatten()
                .map(|root| root.join("etc").join("nginx"))
                .find(|dir| dir.join("mime.types").is_file() && dir.join("fastcgi_params").is_file())?;
            Some((nginx.version, vec![("nginx", nginx.path), ("conf/mime.types", conf.join("mime.types")), ("conf/fastcgi_params", conf.join("fastcgi_params"))]))
        }
        Kind::Redis => {
            let server = platform::system_program("redis-server", "--version", "v=")?;
            let cli = server.path.with_file_name("redis-cli");
            cli.is_file().then(|| (server.version, vec![("redis-server", server.path), ("redis-cli", cli)]))
        }
        Kind::Memcached => platform::system_program("memcached", "-V", "memcached ").map(|m| (m.version, vec![("bin/memcached", m.path)])),
        _ => None,
    }
}

/// `apps/<engine>-<ver>` holds links to the installed program and the files it needs. glint
/// runs it as the user with its own config and never touches the system service or `/etc`.
fn link_system(kind: Kind, version: &str, paths: &EnvPaths) -> Result<PathBuf, String> {
    let label = kind.label();
    let (pkg, what) = match kind {
        Kind::Apache => (platform::Pkg::Apache, "Apache httpd with mod_proxy_fcgi"),
        Kind::Nginx => (platform::Pkg::Nginx, "Nginx"),
        Kind::Redis => (platform::Pkg::Redis, "Redis (redis-server and redis-cli)"),
        Kind::Memcached => (platform::Pkg::Memcached, "Memcached"),
        _ => return Err(format!("{label} is not provided by the system")),
    };
    let (found, links) =
        system_engine(kind).ok_or_else(|| format!("No {what} found. Install it once, then click Install again: {}", platform::install_hint(pkg)))?;
    let dest = paths.app_dir(kind, version);
    let _ = fs::remove_dir_all(&dest);
    let mut note = format!("system {label} {found}\n");
    for (name, target) in &links {
        let link = dest.join(name);
        let dir = link.parent().unwrap_or(&dest);
        fs::create_dir_all(dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
        platform::link(target, &link)?;
        note.push_str(&format!("{name}={}\n", target.display()));
    }
    fs::write(dest.join("glint-system.txt"), note).map_err(|e| format!("Could not write glint-system.txt: {e}"))?;
    Ok(dest)
}

/// Install a local archive (drag and drop or "Install from file…") without downloading.
pub fn spawn_install_file(kind: Kind, version: String, file: PathBuf, paths: EnvPaths) -> Receiver<JobMsg> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let result = if file.is_file() {
            fs::create_dir_all(paths.root.join("apps"))
                .map_err(|e| format!("Could not create apps: {e}"))
                .and_then(|_| finish(kind, &version, &file, &paths, &tx, &Cancel::default()))
        } else {
            Err(format!("{} is not a file", file.display()))
        };
        let _ = tx.send(JobMsg::Done(result));
    });
    rx
}

/// The step shared by downloads and local files: extract or copy, then the engine's `post`.
fn finish(kind: Kind, version: &str, file: &Path, paths: &EnvPaths, tx: &mpsc::Sender<JobMsg>, cancel: &Cancel) -> Result<PathBuf, String> {
    if kind == Kind::Rust {
        return Err(String::from("Rust installs through rustup: use Install… instead of a local file"));
    }
    let dest = place(kind, version, file, paths, tx, cancel)?;
    let engine = engines::get(kind);
    // A zip unpacked without unzip (python3 -m zipfile) comes out without its execute bits.
    for path in std::iter::once(engine.exe).chain(engine.shims.iter().map(|s| s.path)).filter(|p| !p.is_empty()) {
        platform::make_executable(&engines::resolve(&dest, path));
    }
    if let Some(post) = engine.post {
        post(&dest)?;
    }
    Ok(dest)
}

/// Extract or copy into `apps\<kind>-<ver>`.
fn place(kind: Kind, version: &str, file: &Path, paths: &EnvPaths, tx: &mpsc::Sender<JobMsg>, cancel: &Cancel) -> Result<PathBuf, String> {
    let dest = paths.app_dir(kind, version);
    let _ = tx.send(JobMsg::Progress(String::from("extracting")));
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if platform::is_archive(&name) {
        extract(file, &dest, tx, cancel)?;
    } else {
        install_file(kind, file, &name, &dest)?;
    }
    Ok(dest)
}

/// Runs the platform's unpack command for `file` into a fresh `dir`.
fn unpack(file: &Path, dir: &Path, cancel: &Cancel) -> Result<(), String> {
    let _ = fs::remove_dir_all(dir);
    fs::create_dir_all(dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    // tar's own messages go to a file: a deep tree (Flutter, Android) can fail on path length.
    let errors = dir.with_extension("tar-errors.txt");
    let mut cmd = platform::extract(file, dir)?;
    cmd.stdin(Stdio::null()).stdout(Stdio::null());
    match fs::File::create(&errors) {
        Ok(log) => cmd.stderr(Stdio::from(log)),
        Err(_) => cmd.stderr(Stdio::null()),
    };
    let tool = cmd.get_program().to_string_lossy().into_owned();
    let status = run_cancellable(cmd, cancel, || {});
    let said = fs::read_to_string(&errors).unwrap_or_default();
    let _ = fs::remove_file(&errors);
    match status {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => {
            let _ = fs::remove_dir_all(dir);
            let last = said.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
            let hint = if cfg!(windows) && (dir.as_os_str().len() > 120 || said.to_lowercase().contains("too long")) {
                " Paths inside this archive are long: use a shorter data folder or enable Windows long paths (LongPathsEnabled)."
            } else {
                ""
            };
            Err(format!("Could not extract {} ({s}): {last}{hint}", file.display()))
        }
        Err(e) => {
            let _ = fs::remove_dir_all(dir);
            Err(if e == CANCELLED { e } else { format!("Could not run {tool}: {e}") })
        }
    }
}

fn extract(file: &Path, dest: &Path, tx: &mpsc::Sender<JobMsg>, cancel: &Cancel) -> Result<(), String> {
    let partial = partial_path(dest);
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Could not create {}: {e}", parent.display()))?;
    }
    unpack(file, &partial, cancel)?;
    if let Some(inner) = single_top_dir(&partial) {
        let _ = fs::remove_dir_all(dest);
        fs::rename(&inner, dest).map_err(|e| format!("Could not move {}: {e}", inner.display()))?;
        let _ = fs::remove_dir_all(&partial);
    } else {
        let _ = fs::remove_dir_all(dest);
        fs::rename(&partial, dest).map_err(|e| format!("Could not finish install: {e}"))?;
    }
    let _ = tx.send(JobMsg::Progress(String::from("installed")));
    Ok(())
}

/// Unpacks a second archive of a release into an existing install dir (same flattening).
fn merge(file: &Path, dest: &Path, cancel: &Cancel) -> Result<(), String> {
    let mut name = dest.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(".part-extract");
    let tmp = dest.with_file_name(name);
    unpack(file, &tmp, cancel)?;
    let top = single_top_dir(&tmp).unwrap_or_else(|| tmp.clone());
    let entries = fs::read_dir(&top).map_err(|e| format!("Could not read {}: {e}", top.display()))?;
    for entry in entries.flatten() {
        let to = dest.join(entry.file_name());
        if to.is_dir() {
            let _ = fs::remove_dir_all(&to);
        } else {
            let _ = fs::remove_file(&to);
        }
        fs::rename(entry.path(), &to).map_err(|e| format!("Could not move {}: {e}", entry.path().display()))?;
        platform::make_executable(&to);
    }
    let _ = fs::remove_dir_all(&tmp);
    Ok(())
}

fn install_file(kind: Kind, file: &Path, name: &str, dest: &Path) -> Result<(), String> {
    let _ = fs::remove_dir_all(dest);
    fs::create_dir_all(dest).map_err(|e| format!("Could not create {}: {e}", dest.display()))?;
    // A single-file engine gets its table name (`mkcert.exe`), whatever the download was called.
    let single = engines::get(kind).single;
    let name = if single.is_empty() { name } else { single };
    fs::copy(file, dest.join(name)).map_err(|e| format!("Could not copy {name}: {e}"))?;
    // Downloads arrive without the execute bit (mkcert, an AppImage).
    platform::make_executable(&dest.join(name));
    Ok(())
}

fn partial_path(dest: &Path) -> PathBuf {
    let mut name = dest.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(".partial");
    dest.with_file_name(name)
}

/// One directory plus loose readme files (Apache zip) still counts as the root. A macOS
/// `.app` bundle is the content itself, never a root to flatten.
fn single_top_dir(dir: &Path) -> Option<PathBuf> {
    let mut dirs = Vec::new();
    for entry in fs::read_dir(dir).ok()? {
        let entry = entry.ok()?;
        if entry.file_type().ok()?.is_dir() {
            dirs.push(entry.path());
            if dirs.len() > 1 {
                return None;
            }
        } else if is_program(&entry.path()) {
            // Programs at the top (Hurl: hurl.exe + completions\) mean the top is the root.
            return None;
        }
    }
    dirs.pop().filter(|d| !d.extension().is_some_and(|e| e.eq_ignore_ascii_case("app")))
}

/// `.exe`/`.dll`/`.phar`, or (Unix) an executable file without an extension (`php-fpm`).
fn is_program(path: &Path) -> bool {
    let name = path.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if [".exe", ".dll", ".phar"].iter().any(|ext| name.ends_with(ext)) {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if !name.contains('.') && fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0) {
            return true;
        }
    }
    false
}

pub fn installed(paths: &EnvPaths, kind: Kind) -> Vec<String> {
    if kind == Kind::Rust {
        return super::rust::installed(paths);
    }
    let engine = engines::get(kind);
    if !engine.versioned {
        if !paths.app_dir(kind, "").join(engine.single).is_file() {
            return Vec::new();
        }
        return builtin()
            .into_iter()
            .filter(|r| r.kind == kind)
            .map(|r| r.version)
            .take(1)
            .collect();
    }
    let dir = paths.root.join("apps");
    let prefix = format!("{}-", kind.slug());
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut versions: Vec<String> = entries
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().to_str().map(str::to_string))
        .filter_map(|name| name.strip_prefix(&prefix).map(str::to_string))
        .filter(|ver| !ver.ends_with(".partial"))
        .collect();
    versions.sort_by(|a, b| version_cmp(a, b));
    versions
}

pub fn uninstall(paths: &EnvPaths, kind: Kind, ver: &str) -> Result<(), String> {
    if kind == Kind::Rust {
        return super::rust::uninstall(paths, ver);
    }
    let dir = paths.app_dir(kind, ver);
    if !dir.exists() {
        return Ok(());
    }
    fs::remove_dir_all(&dir).map_err(|e| format!("Could not remove {}: {e}", dir.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("glint-test-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn sizes() {
        let headers = "HTTP/1.1 302 Found\r\nContent-Length: 0\r\nLocation: x\r\n\r\nHTTP/2 200 \r\ncontent-type: application/zip\r\ncontent-length: 1869410092\r\n\r\n";
        assert_eq!(size_from_headers(headers), Some(1_869_410_092));
        assert_eq!(size_from_headers("HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\n\r\n"), None);
        assert_eq!(size_from_headers("HTTP/1.1 200 OK\r\n\r\n"), None);
        assert_eq!(human_size(1_869_410_092), "1.74 GB");
        assert_eq!(human_size(11_348_991), "10.8 MB");
    }

    #[test]
    fn php_windows_falls_back_to_archives() {
        let current = Release::new(Kind::Php, "8.5.1", "https://windows.php.net/downloads/releases/php-8.5.1-nts-Win32-vs17-x64.zip");
        assert_eq!(urls(&current)[1], "https://windows.php.net/downloads/releases/archives/php-8.5.1-nts-Win32-vs17-x64.zip");
        let archived = Release::new(Kind::Php, "7.4.33", "https://windows.php.net/downloads/releases/archives/php-7.4.33-nts-Win32-vc15-x64.zip");
        assert_eq!(urls(&archived), [archived.url.as_str()]);
    }

    #[test]
    fn cancel_removes_the_part() {
        let root = temp_root("cancel");
        let paths = EnvPaths::new(root.to_str().unwrap());
        let cancel = Cancel::default();
        cancel.store(true, Ordering::Relaxed);
        // Cancelled before it starts: nothing may be downloaded or left behind.
        let rel = Release::new(Kind::Hurl, "9.9.9", "file:///glint-no-such-file/hurl-9.9.9.zip");
        let rx = spawn_install_with(rel, paths.clone(), cancel);
        let mut done = None;
        while let Ok(msg) = rx.recv_timeout(std::time::Duration::from_secs(60)) {
            if let JobMsg::Done(result) = msg {
                done = Some(result);
                break;
            }
        }
        assert_eq!(done.expect("install did not finish").unwrap_err(), CANCELLED);
        let left: Vec<_> = fs::read_dir(paths.downloads()).map(|d| d.flatten().collect()).unwrap_or_default();
        assert!(left.is_empty(), "{left:?}");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn partial_not_installed() {
        let root = temp_root("partial");
        let paths = EnvPaths::new(root.to_str().unwrap());
        fs::create_dir_all(paths.root.join("apps").join("php-8.3.32.partial")).unwrap();
        assert!(installed(&paths, Kind::Php).is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    #[ignore]
    fn install_builtin_real() {
        for rel in builtin() {
            let root = temp_root(&format!("real-{}-{}", rel.kind.slug(), rel.version));
            let paths = EnvPaths::new(root.to_str().unwrap());
            let (tx, _rx) = mpsc::channel();
            let dest = install(&rel, &paths, &tx, &Cancel::default())
                .unwrap_or_else(|e| panic!("{} {}: {e}", rel.kind.label(), rel.version));
            let engine = engines::get(rel.kind);
            assert!(engines::resolve(&dest, engine.exe).is_file(), "{} layout", engine.label);
            match rel.kind {
                Kind::Php => {
                    let ini = fs::read_to_string(dest.join("php.ini")).unwrap();
                    assert!(!cfg!(windows) || ini.contains("extension_dir = \"ext\""), "no extension_dir");
                    let out = run_hidden(
                        Command::new(dest.join(platform::exe("php")))
                            .arg("-m")
                            .arg("-c")
                            .arg(dest.join("php.ini")),
                    )
                    .output()
                    .unwrap();
                    let mods = String::from_utf8_lossy(&out.stdout).to_ascii_lowercase();
                    assert!(mods.contains("pdo_mysql"), "{} modules: {mods}", rel.version);
                    assert!(mods.contains("mbstring"), "{} modules: {mods}", rel.version);
                }
                Kind::Composer => assert!(!cfg!(windows) || dest.join("composer.bat").is_file()),
                _ => {}
            }
            let _ = fs::remove_dir_all(root);
        }
    }

    #[test]
    fn no_flatten_with_top_level_exe() {
        let root = temp_root("noflat");
        fs::create_dir_all(root.join("completions")).unwrap();
        fs::write(root.join("hurl.exe"), "x").unwrap();
        assert_eq!(single_top_dir(&root), None);
        fs::remove_file(root.join("hurl.exe")).unwrap();
        fs::write(root.join("ReadMe.txt"), "x").unwrap();
        assert_eq!(single_top_dir(&root), Some(root.join("completions")));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn local_zip_install_flattens() {
        let root = temp_root("local");
        let src = root.join("src");
        fs::create_dir_all(src.join("Apache24").join("bin")).unwrap();
        fs::write(src.join("Apache24").join("bin").join("httpd.txt"), "x").unwrap();
        fs::write(src.join("ReadMe.txt"), "x").unwrap();
        // bsdtar (Windows, macOS) writes zip from the name; GNU tar (Linux) gets a tar.gz.
        let (zip, flag) = if cfg!(target_os = "linux") { (root.join("httpd-2.4.1.tar.gz"), "-czf") } else { (root.join("httpd-2.4.1-x-Win64-VS17.zip"), "-acf") };
        let ok = run_hidden(Command::new("tar").arg(flag).arg(&zip).arg("-C").arg(&src).args(["Apache24", "ReadMe.txt"]))
            .status()
            .unwrap()
            .success();
        assert!(ok, "tar -a failed");
        let paths = EnvPaths::new(root.join("data").to_str().unwrap());
        let rx = spawn_install_file(Kind::Apache, "2.4.1".into(), zip, paths.clone());
        let mut done = None;
        while let Ok(msg) = rx.recv_timeout(std::time::Duration::from_secs(30)) {
            if let JobMsg::Done(result) = msg {
                done = Some(result);
                break;
            }
        }
        let dest = done.expect("install did not finish").unwrap();
        assert!(dest.join("bin").join("httpd.txt").is_file());
        assert_eq!(installed(&paths, Kind::Apache), vec!["2.4.1".to_string()]);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn sha_mismatch_cleans() {
        let root = temp_root("sha");
        let paths = EnvPaths::new(root.to_str().unwrap());
        let source = root.join("payload.zip");
        fs::write(&source, b"not a zip").unwrap();
        let url = format!("file:///{}", source.to_string_lossy().replace('\\', "/"));
        let rel = Release {
            sha256: Some("deadbeef".to_string()),
            file: "php-8.3.32.zip".to_string(),
            ..Release::new(Kind::Php, "8.3.32", &url)
        };
        let rx = spawn_install(rel, paths.clone());
        let mut done = None;
        while let Ok(msg) = rx.recv_timeout(std::time::Duration::from_secs(30)) {
            if let JobMsg::Done(result) = msg {
                done = Some(result);
                break;
            }
        }
        let err = done.expect("install did not finish").unwrap_err();
        assert!(err.contains("SHA256"), "{err}");
        assert!(!paths.root.join("apps").join("php-8.3.32").exists());
        assert!(!paths.root.join("apps").join("php-8.3.32.partial").exists());
        let _ = fs::remove_dir_all(root);
    }

    /// Resume and cancel against a real server (Mailpit zip, 11 MB) in a temp root.
    #[test]
    #[ignore]
    fn real_resume_and_cancel() {
        let root = temp_root("resume");
        let paths = EnvPaths::new(root.to_str().unwrap());
        let listed = super::super::catalog::fetch_index(Kind::Mailpit).unwrap();
        println!("index: {} Mailpit versions, {} with sha256 (none means the GitHub API was rate-limited and the atom feed answered)", listed.len(), listed.iter().filter(|r| r.sha256.is_some()).count());
        // The digest GitHub publishes for this asset, so the resumed file is verified.
        let rel = Release {
            sha256: Some(String::from("6a562cb4d37d5806fa024e0614de7513e0b132934d47bd9b249bed1ff31eced3")),
            ..Release::new(Kind::Mailpit, "1.34.1", "https://github.com/axllent/mailpit/releases/download/v1.34.1/mailpit-windows-amd64.zip")
        };
        fs::create_dir_all(paths.downloads()).unwrap();
        let part = paths.downloads().join(format!("{}.{}.part", rel.file, rel.version));
        // A kept `.part` holding the first 4 MB, as an interrupted download leaves it.
        let ok = run_hidden(Command::new("curl").args(["-fsL", "-r", "0-3999999", "-o"]).arg(&part).arg(&rel.url)).status().unwrap().success();
        assert!(ok && fs::metadata(&part).unwrap().len() == 4_000_000);
        let rx = spawn_install(rel.clone(), paths.clone());
        let mut first = None;
        let mut done = None;
        while let Ok(msg) = rx.recv_timeout(std::time::Duration::from_secs(600)) {
            match msg {
                JobMsg::Progress(text) if text.starts_with("downloading") && first.is_none() => first = Some(text),
                JobMsg::Progress(_) => {}
                JobMsg::Done(result) => {
                    done = Some(result);
                    break;
                }
            }
        }
        let dest = done.expect("finished").unwrap();
        println!("resume: {} {} first progress {:?}; sha256 {} verified; installed {}", rel.kind.label(), rel.version, first, rel.sha256.as_deref().unwrap_or(""), dest.join("mailpit.exe").is_file());
        assert!(dest.join("mailpit.exe").is_file() && !part.exists());

        let node = Release::new(Kind::Node, "26.14.0", "https://nodejs.org/dist/v26.14.0/node-v26.14.0-win-x64.zip");
        let cancel = Cancel::default();
        let rx = spawn_install_with(node.clone(), paths.clone(), cancel.clone());
        let mut done = None;
        let mut last = String::new();
        while let Ok(msg) = rx.recv_timeout(std::time::Duration::from_secs(600)) {
            match msg {
                JobMsg::Progress(text) => {
                    if text.starts_with("downloading") {
                        cancel.store(true, Ordering::Relaxed);
                    }
                    last = text;
                }
                JobMsg::Done(result) => {
                    done = Some(result);
                    break;
                }
            }
        }
        let left: Vec<String> = fs::read_dir(paths.downloads()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.contains("node")).collect();
        println!("cancel: last progress {last:?}; result {:?}; node files left in downloads: {left:?}; installed: {:?}", done, installed(&paths, Kind::Node));
        assert_eq!(done.expect("finished").unwrap_err(), CANCELLED);
        assert!(left.is_empty() && installed(&paths, Kind::Node).is_empty());
        let _ = fs::remove_dir_all(root);
    }
}
