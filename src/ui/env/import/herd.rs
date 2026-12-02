use std::fs;
use std::path::{Path, PathBuf};

use super::super::framework;
use super::{push_site, series, short_series, subdirs, Found};

/// Herd's home: `%USERPROFILE%\.config\herd` on Windows, `~/Library/Application Support/Herd`
/// on macOS. Herd has no Linux build.
pub fn default_root() -> Option<PathBuf> {
    let home = super::super::super::config::home_dir();
    if cfg!(windows) {
        Some(home.join(".config").join("herd"))
    } else if cfg!(target_os = "macos") {
        Some(home.join("Library").join("Application Support").join("Herd"))
    } else {
        None
    }
}

/// Herd keeps Valet's layout under `config/valet`: `config.json` (`tld`, parked `paths`),
/// `Sites/<name>` links, `Nginx/<name>.<tld>` per-site configs (first line
/// `# ISOLATED_PHP_VERSION=…` when isolated) and `Certificates/<name>.<tld>.crt` when secured.
/// Only these are read; Herd's databases come through the running-server dump.
pub fn detect(root: &Path) -> Option<Found> {
    let valet = root.join("config").join("valet");
    let (tld, parked) = parse_config(&fs::read_to_string(valet.join("config.json")).ok()?)?;
    // Windows keeps php.ini next to the binary (`bin/php83`), macOS in `config/php/83`.
    let php_bins: Vec<PathBuf> = subdirs(&root.join("bin"))
        .into_iter()
        .chain(subdirs(&root.join("config").join("php")))
        .filter(|d| d.join("php.ini").is_file() && series(d).is_some())
        .collect();
    let mut by_version = php_bins.clone();
    by_version.sort_by_key(|d| series(d).map(|s| super::version_key(&s)));
    let default_php = by_version.last().and_then(|d| series(d)).unwrap_or_default();
    let services = root.join("bin").join("services");
    let mysql_bins = ["mysql", "mariadb"]
        .iter()
        .flat_map(|kind| subdirs(&services.join(kind)))
        .filter(|d| d.join("bin").is_dir())
        .collect();
    let sites_dir = valet.join("Sites");
    // Links first: Valet serves a linked name before a parked folder of the same name.
    let mut projects: Vec<(String, PathBuf)> = folders(&sites_dir)
        .into_iter()
        .map(|(name, link)| {
            let target = fs::read_link(&link).map(|t| sites_dir.join(t)).unwrap_or(link);
            let target = target.to_string_lossy().trim_start_matches(r"\\?\").to_string();
            (name, PathBuf::from(target))
        })
        .collect();
    for path in parked {
        projects.extend(folders(&path));
    }
    let mut sites = Vec::new();
    for (name, dir) in projects {
        let host = format!("{}.{tld}", slug(&name));
        let valet_name = format!("{}.{tld}", name.to_lowercase());
        let file = |dir: &str, name: &str| valet.join(dir).join(name);
        let php = [&valet_name, &host]
            .iter()
            .find_map(|n| fs::read_to_string(file("Nginx", n)).ok().and_then(|t| isolated_php(&t)))
            .unwrap_or_else(|| default_php.clone());
        let ssl = [&valet_name, &host].iter().any(|n| file("Certificates", &format!("{n}.crt")).is_file());
        push_site(&mut sites, &host, framework::docroot(&dir), ssl, php);
    }
    Some(Found {
        kind: "Herd",
        root: root.to_path_buf(),
        sites,
        php_bins,
        mysql_bins,
        datadirs: Vec::new(),
        nginx_only: Vec::new(),
    })
}

/// Valet's `config.json` → (tld, parked paths). A missing tld is Herd's default `test`.
pub fn parse_config(text: &str) -> Option<(String, Vec<PathBuf>)> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    let tld = value.get("tld").and_then(|t| t.as_str()).unwrap_or("test").trim_matches('.').to_lowercase();
    let paths = value
        .get("paths")
        .and_then(|p| p.as_array())
        .map(|items| items.iter().filter_map(|p| p.as_str()).map(PathBuf::from).collect())
        .unwrap_or_default();
    Some((tld, paths))
}

/// `# ISOLATED_PHP_VERSION=php@8.3`, `=php83` or `=83` on the first line → `8.3`.
pub fn isolated_php(nginx_conf: &str) -> Option<String> {
    let value = nginx_conf.lines().next()?.trim().strip_prefix("# ISOLATED_PHP_VERSION=")?;
    let digits: String = value.chars().filter(char::is_ascii_digit).collect();
    short_series(digits.parse().ok()?)
}

/// A folder name as a host label: `My_App` → `my-app`.
pub fn slug(name: &str) -> String {
    let slug: String = name
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    slug.trim_matches('-').to_string()
}

/// Visible subfolders (links followed), sorted by name.
fn folders(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
        .filter(|(name, path)| !name.starts_with('.') && path.is_dir())
        .collect();
    out.sort();
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A Herd home as documented for Windows, plus projects, under `base`. Returns the Herd root.
    /// Parked: `shop` (Laravel, isolated PHP 8.3) and `blog` (plain PHP, secured).
    /// Linked: `api`, a junction/symlink when the OS allows one without admin, else a folder.
    pub(crate) fn fixture(base: &Path) -> PathBuf {
        let _ = fs::remove_dir_all(base);
        // `base` stands for %USERPROFILE%: Herd's home and its default parked folder.
        let herd = base.join(".config").join("herd");
        let valet = herd.join("config").join("valet");
        let parked = base.join("Herd");
        let linked = base.join("elsewhere").join("api");
        for dir in [
            valet.join("Sites"),
            valet.join("Nginx"),
            valet.join("Certificates"),
            herd.join("bin").join("php83"),
            herd.join("bin").join("php84"),
            herd.join("bin").join("services").join("mysql").join("8.0.36").join("bin"),
            // Herd for Windows leaves this one empty (herd-community#991).
            herd.join("config").join("php").join("83"),
            parked.join("shop").join("public"),
            parked.join("blog"),
            parked.join(".cache"),
            linked.clone(),
        ] {
            fs::create_dir_all(dir).unwrap();
        }
        let json = serde_json::json!({
            "tld": "test",
            "loopback": "127.0.0.1",
            "paths": [valet.join("Sites"), parked],
        });
        fs::write(valet.join("config.json"), json.to_string()).unwrap();
        fs::write(parked.join("shop").join("artisan"), "<?php").unwrap();
        fs::write(parked.join("shop").join("public").join("index.php"), "<?php").unwrap();
        fs::write(parked.join("blog").join("index.php"), "<?php").unwrap();
        fs::write(linked.join("index.php"), "<?php").unwrap();
        fs::write(valet.join("Nginx").join("shop.test"), "# ISOLATED_PHP_VERSION=83\nserver {\n    listen 127.0.0.1:80;\n    server_name shop.test www.shop.test *.shop.test;\n}\n").unwrap();
        fs::write(valet.join("Nginx").join("blog.test"), "server {\n    listen 127.0.0.1:443 ssl;\n    server_name blog.test;\n}\n").unwrap();
        fs::write(valet.join("Certificates").join("blog.test.crt"), "-----BEGIN CERTIFICATE-----\n").unwrap();
        for v in ["php83", "php84"] {
            fs::write(herd.join("bin").join(v).join("php.ini"), "memory_limit=512M\nupload_max_filesize=64M\nextension=gd\n;extension=zip\n").unwrap();
        }
        let link = valet.join("Sites").join("api");
        if !make_link(&linked, &link) {
            fs::create_dir_all(&link).unwrap();
            fs::write(link.join("index.php"), "<?php").unwrap();
        }
        herd
    }

    fn make_link(target: &Path, link: &Path) -> bool {
        #[cfg(windows)]
        {
            std::process::Command::new("cmd")
                .arg("/C")
                .arg("mklink")
                .arg("/J")
                .arg(link)
                .arg(target)
                .output()
                .is_ok_and(|o| o.status.success())
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(target, link).is_ok()
        }
    }

    /// Under the long spelling of `%TEMP%`, so link targets compare equal to the paths made here.
    pub(crate) fn base(tag: &str) -> PathBuf {
        let temp = std::env::temp_dir();
        let long = fs::canonicalize(&temp).map(|p| PathBuf::from(p.to_string_lossy().trim_start_matches(r"\\?\"))).unwrap_or(temp);
        long.join(format!("glint-herd-{tag}-{}", std::process::id()))
    }

    #[test]
    fn parses_config_and_isolation() {
        let (tld, paths) = parse_config(r#"{"tld":"local","paths":["C:\\Users\\u\\Herd","D:\\code"]}"#).unwrap();
        assert_eq!((tld.as_str(), paths.len()), ("local", 2));
        assert_eq!(paths[0], PathBuf::from(r"C:\Users\u\Herd"));
        assert_eq!(parse_config("{}").unwrap(), (String::from("test"), Vec::new()));
        assert_eq!(parse_config("not json"), None);
        for line in ["# ISOLATED_PHP_VERSION=83", "# ISOLATED_PHP_VERSION=php@8.3", "# ISOLATED_PHP_VERSION=php83\n"] {
            assert_eq!(isolated_php(&format!("{line}\nserver {{}}")).as_deref(), Some("8.3"), "{line}");
        }
        assert_eq!(isolated_php("server {}\n# ISOLATED_PHP_VERSION=83"), None);
        assert_eq!(isolated_php("# ISOLATED_PHP_VERSION=php"), None);
        assert_eq!(slug("My_App"), "my-app");
    }

    #[test]
    fn detects_fixture() {
        let base = base("detect");
        let herd = fixture(&base);
        let found = detect(&herd).unwrap();
        let got: Vec<(&str, PathBuf, &str, bool)> =
            found.sites.iter().map(|s| (s.host.as_str(), s.root.clone(), s.php.as_str(), s.ssl)).collect();
        let parked = base.join("Herd");
        let link = herd.join("config").join("valet").join("Sites").join("api");
        let is_link = fs::symlink_metadata(&link).unwrap().file_type().is_symlink();
        println!("linked site is a {}", if is_link { "junction/symlink" } else { "plain folder" });
        let linked = if is_link { base.join("elsewhere").join("api") } else { link };
        assert_eq!(
            got,
            vec![
                ("api.test", linked, "8.4", false),
                ("blog.test", parked.join("blog"), "8.4", true),
                ("shop.test", parked.join("shop").join("public"), "8.3", false),
            ]
        );
        let bins: Vec<String> = found.php_bins.iter().filter_map(|b| series(b)).collect();
        assert_eq!(bins, vec!["8.3", "8.4"]);
        assert_eq!(found.mysql_bins.len(), 1);
        assert!(found.datadirs.is_empty(), "Herd data dirs are never used");
        assert_eq!(detect(&base.join("nope")), None);
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn default_root_per_os() {
        let root = default_root();
        if cfg!(windows) {
            assert!(root.unwrap().ends_with(".config/herd"));
        } else if cfg!(target_os = "macos") {
            assert!(root.unwrap().ends_with("Library/Application Support/Herd"));
        } else {
            assert_eq!(root, None);
        }
    }
}
