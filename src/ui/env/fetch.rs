use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver};

use super::catalog::{builtin, version_cmp, Release};
use super::paths::{EnvPaths, Kind};
use super::platform::run_hidden;

pub enum JobMsg {
    Progress(String),
    Done(Result<PathBuf, String>),
}

pub fn spawn_install(rel: Release, paths: EnvPaths) -> Receiver<JobMsg> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let result = install(&rel, &paths, &tx);
        let _ = tx.send(JobMsg::Done(result));
    });
    rx
}

fn install(rel: &Release, paths: &EnvPaths, tx: &mpsc::Sender<JobMsg>) -> Result<PathBuf, String> {
    fs::create_dir_all(paths.downloads())
        .map_err(|e| format!("Could not create {}: {e}", paths.downloads().display()))?;
    fs::create_dir_all(paths.root.join("apps"))
        .map_err(|e| format!("Could not create apps: {e}"))?;

    let _ = tx.send(JobMsg::Progress(String::from("downloading")));
    let part = paths.downloads().join(format!("{}.part", rel.file));
    let file = paths.downloads().join(&rel.file);
    let _ = fs::remove_file(&part);
    let status = run_hidden(Command::new("curl").args([
        "-fL",
        "--retry",
        "2",
        "--no-progress-meter",
        "-o",
        &part.to_string_lossy(),
        &rel.url,
    ]))
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null())
    .status();
    match status {
        Ok(s) if s.success() => {}
        Ok(s) => {
            let _ = fs::remove_file(&part);
            return Err(format!("Download failed ({s}): {}", rel.url));
        }
        Err(e) => {
            let _ = fs::remove_file(&part);
            return Err(format!("Could not run curl: {e}"));
        }
    }
    let _ = fs::remove_file(&file);
    fs::rename(&part, &file).map_err(|e| format!("Could not rename download: {e}"))?;

    if let Some(expected) = &rel.sha256 {
        let _ = tx.send(JobMsg::Progress(String::from("verifying")));
        let actual = file_sha256(&file)?;
        if !actual.eq_ignore_ascii_case(expected.trim()) {
            let _ = fs::remove_file(&file);
            return Err(format!(
                "SHA256 mismatch for {}: expected {expected}, got {actual}",
                rel.file
            ));
        }
    }

    let dest = paths.app_dir(rel.kind, &rel.version);
    let _ = tx.send(JobMsg::Progress(String::from("extracting")));
    if rel.file.ends_with(".zip") {
        extract(&file, &dest, tx)?;
    } else {
        install_file(rel, &file, &dest)?;
    }
    if rel.kind == Kind::Php {
        super::phpini::prepare(&dest)?;
    }
    Ok(dest)
}

fn extract(file: &Path, dest: &Path, tx: &mpsc::Sender<JobMsg>) -> Result<(), String> {
    let partial = partial_path(dest);
    let _ = fs::remove_dir_all(&partial);
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Could not create {}: {e}", parent.display()))?;
    }
    fs::create_dir_all(&partial).map_err(|e| format!("Could not create {}: {e}", partial.display()))?;
    let status = run_hidden(Command::new("tar").args([
        "-xf",
        &file.to_string_lossy(),
        "-C",
        &partial.to_string_lossy(),
    ]))
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null())
    .status();
    match status {
        Ok(s) if s.success() => {}
        Ok(s) => {
            let _ = fs::remove_dir_all(&partial);
            return Err(format!("Could not extract {} ({s})", file.display()));
        }
        Err(e) => {
            let _ = fs::remove_dir_all(&partial);
            return Err(format!("Could not run tar: {e}"));
        }
    }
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

fn install_file(rel: &Release, file: &Path, dest: &Path) -> Result<(), String> {
    let _ = fs::remove_dir_all(dest);
    fs::create_dir_all(dest).map_err(|e| format!("Could not create {}: {e}", dest.display()))?;
    match rel.kind {
        Kind::Composer => {
            fs::copy(file, dest.join("composer.phar"))
                .map_err(|e| format!("Could not copy composer.phar: {e}"))?;
            fs::write(dest.join("composer.bat"), "@php \"%~dp0composer.phar\" %*\r\n")
                .map_err(|e| format!("Could not write composer.bat: {e}"))?;
        }
        Kind::Mkcert => {
            fs::copy(file, dest.join("mkcert.exe"))
                .map_err(|e| format!("Could not copy mkcert.exe: {e}"))?;
        }
        _ => {
            fs::copy(file, dest.join(&rel.file))
                .map_err(|e| format!("Could not copy {}: {e}", rel.file))?;
        }
    }
    Ok(())
}

fn partial_path(dest: &Path) -> PathBuf {
    let mut name = dest.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(".partial");
    dest.with_file_name(name)
}

fn file_sha256(file: &Path) -> Result<String, String> {
    let mut child = run_hidden(Command::new("certutil").args([
        "-hashfile",
        &file.to_string_lossy(),
        "SHA256",
    ]))
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::null())
    .spawn()
    .map_err(|e| format!("Could not run certutil: {e}"))?;
    let mut out = String::new();
    if let Some(mut stdout) = child.stdout.take() {
        stdout
            .read_to_string(&mut out)
            .map_err(|e| format!("Could not read certutil output: {e}"))?;
    }
    let _ = child.wait();
    sha_from_certutil(&out).ok_or_else(|| String::from("Could not parse certutil output"))
}

fn sha_from_certutil(output: &str) -> Option<String> {
    for line in output.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with("SHA256") || line.starts_with("CertUtil") {
            continue;
        }
        let hex: String = line.chars().filter(|c| !c.is_whitespace()).collect();
        if hex.len() == 64 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return Some(hex.to_ascii_lowercase());
        }
    }
    None
}

/// One directory plus loose readme files (Apache zip) still counts as the root.
fn single_top_dir(dir: &Path) -> Option<PathBuf> {
    let mut dirs = Vec::new();
    for entry in fs::read_dir(dir).ok()? {
        let entry = entry.ok()?;
        if entry.file_type().ok()?.is_dir() {
            dirs.push(entry.path());
            if dirs.len() > 1 {
                return None;
            }
        }
    }
    dirs.pop()
}

pub fn installed(paths: &EnvPaths, kind: Kind) -> Vec<String> {
    if matches!(kind, Kind::Composer | Kind::Mkcert) {
        let (dir, marker) = match kind {
            Kind::Composer => (paths.app_dir(kind, ""), "composer.phar"),
            _ => (paths.app_dir(kind, ""), "mkcert.exe"),
        };
        if !dir.join(marker).is_file() {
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
    fn certutil_parse() {
        let output = "SHA256 hash of x:\\php.zip:\r\nab cd ef 01 23 45 67 89 ab cd ef 01 23 45 67 89 ab cd ef 01 23 45 67 89 ab cd ef 01 23 45 67 89\r\nCertUtil: -hashfile command completed successfully.\r\n";
        assert_eq!(
            sha_from_certutil(output).as_deref(),
            Some("abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789")
        );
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
            let dest = install(&rel, &paths, &tx)
                .unwrap_or_else(|e| panic!("{} {}: {e}", rel.kind.label(), rel.version));
            match rel.kind {
                Kind::Php => {
                    assert!(dest.join("php.exe").is_file());
                    let ini = fs::read_to_string(dest.join("php.ini")).unwrap();
                    assert!(ini.contains("extension_dir = \"ext\""), "no extension_dir");
                    let out = run_hidden(
                        Command::new(dest.join("php.exe"))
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
                Kind::Apache => {
                    assert!(dest.join("bin").join("httpd.exe").is_file(), "apache layout");
                }
                Kind::Mysql => {
                    assert!(dest.join("bin").join("mysqld.exe").is_file(), "mysql layout");
                }
                Kind::Composer => {
                    assert!(dest.join("composer.phar").is_file());
                    assert!(dest.join("composer.bat").is_file());
                }
                Kind::Mkcert => assert!(dest.join("mkcert.exe").is_file()),
            }
            let _ = fs::remove_dir_all(root);
        }
    }

    #[test]
    fn sha_mismatch_cleans() {
        let root = temp_root("sha");
        let paths = EnvPaths::new(root.to_str().unwrap());
        let source = root.join("payload.zip");
        fs::write(&source, b"not a zip").unwrap();
        let url = format!("file:///{}", source.to_string_lossy().replace('\\', "/"));
        let rel = Release {
            kind: Kind::Php,
            version: "8.3.32".to_string(),
            url,
            sha256: Some("deadbeef".to_string()),
            file: "php-8.3.32.zip".to_string(),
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
}
