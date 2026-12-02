//! Import sites, PHP settings and databases from Laragon, FlyEnv, Herd or any MySQL server.
//! Source files are only read; see `db` for the one exception (a temporary source mysqld).

pub mod db;
pub mod flyenv;
pub mod herd;
pub mod laragon;

use std::fs;
use std::path::{Path, PathBuf};

use super::phpini;
use super::sites::{validate_host, Site, Web};

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub kind: &'static str,
    pub root: PathBuf,
    pub sites: Vec<Site>,
    pub php_bins: Vec<PathBuf>,
    pub mysql_bins: Vec<PathBuf>,
    pub datadirs: Vec<PathBuf>,
    /// Hosts found only in nginx vhosts (Laragon keeps stale ones there).
    pub nginx_only: Vec<String>,
}

const INI_KEYS: [&str; 4] = [
    "memory_limit",
    "upload_max_filesize",
    "post_max_size",
    "max_execution_time",
];

/// Applies the source's enabled `extension=` lines and a few limits to `dst_ini`.
/// Returns the new text and the extensions skipped because `dst_ext_dir` lacks their DLL.
pub fn copy_ini_settings(src_ini: &str, dst_ini: &str, dst_ext_dir: &Path) -> (String, Vec<String>) {
    let mut text = dst_ini.to_string();
    let mut skipped = Vec::new();
    for (name, enabled) in phpini::extensions(src_ini) {
        if !enabled {
            continue;
        }
        if dst_ext_dir.join(format!("php_{name}.dll")).is_file() {
            text = phpini::set_extension(&text, &name, true);
        } else {
            skipped.push(name);
        }
    }
    for key in INI_KEYS {
        if let Some(value) = phpini::get_value(src_ini, key) {
            text = phpini::set_value(&text, key, &value);
        }
    }
    (text, skipped)
}

/// Numeric version inside a name: `mysql-8.4.3-winx64` → `[8, 4, 3]`.
pub(crate) fn version_key(name: &str) -> Vec<u32> {
    let Some(start) = name.find(|c: char| c.is_ascii_digit()) else {
        return Vec::new();
    };
    name[start..]
        .split(|c: char| !c.is_ascii_digit() && c != '.')
        .next()
        .unwrap_or("")
        .split('.')
        .filter_map(|part| part.parse().ok())
        .collect()
}

/// `php-8.3.33-Win32-vs16-x64` → `8.3`; Herd's `php83` / `83` → `8.3`.
pub(crate) fn series(dir: &Path) -> Option<String> {
    match version_key(&dir.file_name()?.to_string_lossy())[..] {
        [major, minor, ..] => Some(format!("{major}.{minor}")),
        [compact] => short_series(compact),
        [] => None,
    }
}

/// `83` → `8.3`.
fn short_series(n: u32) -> Option<String> {
    (10..100).contains(&n).then(|| format!("{}.{}", n / 10, n % 10))
}

/// Subdirectories sorted by version, oldest first.
fn subdirs(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    out.sort_by_key(|p| version_key(&p.file_name().unwrap_or_default().to_string_lossy()));
    out
}

fn conf_files(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("conf")))
        .collect();
    out.sort();
    out
}

fn name_starts(path: &Path, prefix: &str) -> bool {
    path.file_name()
        .is_some_and(|n| n.to_string_lossy().to_ascii_lowercase().starts_with(prefix))
}

/// Adds a site unless its host is invalid (e.g. `localhost`) or already listed.
fn push_site(sites: &mut Vec<Site>, host: &str, root: PathBuf, ssl: bool, php: String) {
    let Ok(host) = validate_host(host) else {
        return;
    };
    if sites.iter().any(|s| s.host == host) {
        return;
    }
    sites.push(Site { host, root, php, ssl, web: Web::Apache, proxy: None, worker: false });
}

fn unquote(value: &str) -> &str {
    value.trim().trim_matches('"').trim()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ini_copy_skips_missing() {
        let ext = std::env::temp_dir().join(format!("glint-import-ext-{}", std::process::id()));
        fs::create_dir_all(&ext).unwrap();
        fs::write(ext.join("php_gd.dll"), "").unwrap();
        let src = "extension=gd\nextension=imagick\n;extension=zip\nmemory_limit=1G\n";
        let dst = ";extension=gd\nmemory_limit = 128M\n";
        let (text, skipped) = copy_ini_settings(src, dst, &ext);
        assert_eq!(skipped, vec![String::from("imagick")]);
        assert!(text.contains("\nmemory_limit = 1G\n"), "{text}");
        assert!(text.starts_with("extension=gd\n"), "{text}");
        assert!(!text.contains("zip"), "{text}");
        let _ = fs::remove_dir_all(ext);
    }

    #[test]
    fn versions() {
        assert_eq!(version_key("mysql-8.4.3-winx64"), vec![8, 4, 3]);
        assert_eq!(series(Path::new("php-8.3.33-Win32-vs16-x64")).as_deref(), Some("8.3"));
        assert_eq!(series(Path::new("php")), None);
        assert_eq!(series(Path::new("php83")).as_deref(), Some("8.3"));
        assert_eq!(series(Path::new("74")).as_deref(), Some("7.4"));
        assert_eq!(series(Path::new("php8")), None);
    }
}
