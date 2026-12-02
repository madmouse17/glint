use std::fs;
use std::path::{Path, PathBuf};

use super::{conf_files, laragon, name_starts, push_site, series, subdirs, Found};

/// FlyEnv data root, e.g. `C:\Program Files\FlyEnv-Data`. `server\host.json` is encrypted,
/// so sites come from the Apache vhosts FlyEnv generates.
pub fn detect(root: &Path) -> Option<Found> {
    let vhosts = root.join("server").join("vhost").join("apache");
    if !vhosts.is_dir() {
        return None;
    }
    let apps = subdirs(&root.join("app"));
    let php_bins: Vec<PathBuf> = apps
        .iter()
        .filter(|d| name_starts(d, "php-") && d.join("php.exe").is_file())
        .cloned()
        .collect();
    let default_php = php_bins.last().and_then(|d| series(d)).unwrap_or_default();
    // FlyEnv nests the zip folder: app\mysql-8.1.0\mysql-8.1.0-winx64\bin\mysqld.exe.
    let mysql_bins = apps
        .iter()
        .filter(|d| name_starts(d, "mysql-"))
        .flat_map(|d| std::iter::once(d.clone()).chain(subdirs(d)))
        .filter(|d| d.join("bin").join("mysqld.exe").is_file())
        .collect();
    let datadirs = subdirs(&root.join("server").join("mysql"))
        .into_iter()
        .filter(|d| name_starts(d, "data"))
        .collect();
    let mut sites = Vec::new();
    for file in conf_files(&vhosts) {
        let Ok(text) = fs::read_to_string(&file) else {
            continue;
        };
        if let Some((host, doc_root, ssl, php)) = parse_vhost(&text) {
            push_site(&mut sites, &host, doc_root, ssl, php.unwrap_or_else(|| default_php.clone()));
        }
    }
    Some(Found {
        kind: "FlyEnv",
        root: root.to_path_buf(),
        sites,
        php_bins,
        mysql_bins,
        datadirs,
        nginx_only: Vec::new(),
    })
}

/// (host, document root, has `*:443`, PHP series from `proxy:fcgi://127.0.0.1:90XY` → `X.Y`).
pub fn parse_vhost(text: &str) -> Option<(String, PathBuf, bool, Option<String>)> {
    let (host, root, ssl) = laragon::parse_vhost(text)?;
    let php = text.split("proxy:fcgi://127.0.0.1:").nth(1).and_then(|rest| {
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        let n = digits.parse::<u32>().ok()?.checked_sub(9000)?;
        (n < 100).then(|| format!("{}.{}", n / 10, n % 10))
    });
    Some((host, root, ssl, php))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Trimmed FlyEnv vhost (server\vhost\apache\<id>.conf), project renamed.
    const VHOST: &str = r#"<VirtualHost *:80>
    ServerAdmin webmaster@example.com
    DocumentRoot "D:/laragon/www/proyek-a"
    ServerName proyek-a.test
    ServerAlias proyek-a.test
    <FilesMatch \.php$>
        <If "-f %{REQUEST_FILENAME}">
            SetHandler "proxy:fcgi://127.0.0.1:9074/"
            ProxyFCGIBackendType GENERIC
        </If>
    </FilesMatch>
</VirtualHost>

<VirtualHost *:443>
    DocumentRoot "D:/laragon/www/proyek-a"
    ServerName proyek-a.test
    SSLEngine On
    <FilesMatch \.php$>
        <If "-f %{REQUEST_FILENAME}">
            SetHandler "proxy:fcgi://127.0.0.1:9074/"
        </If>
    </FilesMatch>
</VirtualHost>
"#;

    #[test]
    fn fcgi_port() {
        let (host, root, ssl, php) = parse_vhost(VHOST).unwrap();
        assert_eq!(host, "proyek-a.test");
        assert_eq!(root, PathBuf::from("D:/laragon/www/proyek-a"));
        assert!(ssl);
        assert_eq!(php.as_deref(), Some("7.4"));
        let other = VHOST.replace("9074", "9083");
        assert_eq!(parse_vhost(&other).unwrap().3.as_deref(), Some("8.3"));
    }
}
