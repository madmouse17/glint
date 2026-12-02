use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use super::paths::EnvPaths;
use super::platform::{self, run_hidden};

/// glint's own CA, kept apart from FlyEnv's and Laragon's mkcert CAs.
pub fn ca_root(paths: &EnvPaths) -> PathBuf {
    paths.root.join("certs").join("ca")
}

pub fn cert_paths(paths: &EnvPaths, host: &str) -> (PathBuf, PathBuf) {
    let dir = paths.certs(host);
    (dir.join("cert.pem"), dir.join("key.pem"))
}

fn mkcert(mkcert: &Path, paths: &EnvPaths, args: &[&std::ffi::OsStr]) -> Result<Output, String> {
    let caroot = ca_root(paths);
    fs::create_dir_all(&caroot).map_err(|e| format!("Could not create {}: {e}", caroot.display()))?;
    let mut cmd = Command::new(mkcert);
    let out = run_hidden(&mut cmd)
        .env("CAROOT", &caroot)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Could not run mkcert: {e}"))?;
    if out.status.success() {
        Ok(out)
    } else {
        Err(format!("mkcert failed: {}", String::from_utf8_lossy(&out.stderr).trim()))
    }
}

/// True when glint's CA exists and sits in the current user's Root store.
/// The file alone is not enough: `ensure_cert` creates the CA without trusting it.
pub fn ca_installed(paths: &EnvPaths) -> bool {
    let pem = ca_root(paths).join("rootCA.pem");
    pem.is_file() && trusted(&pem)
}

fn trusted(pem: &Path) -> bool {
    platform::ca_trusted(pem)
}

/// Trusts glint's CA for the current user; never through sudo. Windows: `mkcert -install`
/// (Windows asks). macOS: the login keychain (macOS asks). Linux: Chrome's and Firefox's
/// NSS stores (needs certutil); the system store is in `trust_note`. Only call on an
/// explicit user action.
pub fn install_ca(mkcert_exe: &Path, paths: &EnvPaths) -> Result<(), String> {
    let caroot = ca_root(paths);
    fs::create_dir_all(&caroot).map_err(|e| format!("Could not create {}: {e}", caroot.display()))?;
    platform::trust_ca(mkcert_exe, &caroot)
}

/// What "Install CA" covers on this OS; on Linux also the one-time root command for CLI
/// tools (curl, PHP) that read the system store instead of the browsers' NSS store.
pub fn trust_note(paths: &EnvPaths) -> Option<String> {
    match std::env::consts::OS {
        "linux" => {
            let release = fs::read_to_string("/etc/os-release").unwrap_or_default();
            let family = platform::family("linux", &release);
            Some(format!(
                "Install CA trusts it in Chrome and Firefox (needs certutil). For curl and PHP, run once: {}",
                platform::system_trust_commands(&ca_root(paths).join("rootCA.pem"), family)
            ))
        }
        "macos" => Some(String::from("Install CA adds it to your login keychain; macOS asks for your password.")),
        _ => None,
    }
}

/// Issues `certs\<host>\cert.pem`/`key.pem` when either is missing. `host` must pass `sites::validate_host`.
pub fn ensure_cert(mkcert_exe: &Path, paths: &EnvPaths, host: &str) -> Result<(PathBuf, PathBuf), String> {
    let (cert, key) = cert_paths(paths, host);
    if cert.is_file() && key.is_file() {
        return Ok((cert, key));
    }
    let dir = paths.certs(host);
    fs::create_dir_all(&dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    mkcert(
        mkcert_exe,
        paths,
        &["-cert-file".as_ref(), cert.as_os_str(), "-key-file".as_ref(), key.as_os_str(), host.as_ref()],
    )?;
    if cert.is_file() && key.is_file() {
        Ok((cert, key))
    } else {
        Err(format!("mkcert did not create the certificate for {host}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cert_paths() {
        let paths = EnvPaths::new("D:\\g");
        let (cert, key) = super::cert_paths(&paths, "pdf.test");
        assert!(cert.ends_with(Path::new("certs").join("pdf.test").join("cert.pem")));
        assert!(key.ends_with(Path::new("certs").join("pdf.test").join("key.pem")));
        assert!(ca_root(&paths).ends_with(Path::new("certs").join("ca")));
    }
}
