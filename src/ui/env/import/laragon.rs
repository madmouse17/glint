use std::fs;
use std::path::PathBuf;

use super::{conf_files, name_starts, push_site, series, subdirs, unquote, Found};

/// First candidate holding `laragon.exe`. Every site gets the highest installed PHP series,
/// because Laragon runs one PHP version globally.
pub fn detect(candidates: &[PathBuf]) -> Option<Found> {
    let root = candidates.iter().find(|r| r.join("laragon.exe").is_file())?;
    let php_bins: Vec<PathBuf> = subdirs(&root.join("bin").join("php"))
        .into_iter()
        .filter(|d| d.join("php.exe").is_file())
        .collect();
    let php = php_bins.last().and_then(|d| series(d)).unwrap_or_default();
    let mut sites = Vec::new();
    let mut nginx_only = Vec::new();
    let etc = root.join("etc");
    for (dir, parse) in [
        ("apache2", parse_vhost as fn(&str) -> Option<(String, PathBuf, bool)>),
        ("nginx", parse_nginx),
    ] {
        for file in conf_files(&etc.join(dir).join("sites-enabled")) {
            let Ok(text) = fs::read_to_string(&file) else {
                continue;
            };
            if let Some((host, doc_root, ssl)) = parse(&text) {
                let before = sites.len();
                push_site(&mut sites, &host, doc_root, ssl, php.clone());
                if dir == "nginx" && sites.len() > before {
                    nginx_only.extend(sites.last().map(|s| s.host.clone()));
                }
            }
        }
    }
    let mysql_bins = subdirs(&root.join("bin").join("mysql"))
        .into_iter()
        .filter(|d| d.join("bin").join("mysqld.exe").is_file())
        .collect();
    let datadirs = subdirs(&root.join("data"))
        .into_iter()
        .filter(|d| name_starts(d, "mysql"))
        .collect();
    Some(Found {
        kind: "Laragon",
        root: root.clone(),
        sites,
        php_bins,
        mysql_bins,
        datadirs,
        nginx_only,
    })
}

/// Apache vhost → (host, document root, has a `*:443` block). Supports Laragon's
/// `define ROOT "..."` / `define SITE "..."` with `${ROOT}` / `${SITE}`.
pub fn parse_vhost(text: &str) -> Option<(String, PathBuf, bool)> {
    let mut defines: Vec<(String, String)> = Vec::new();
    let (mut host, mut root, mut ssl) = (None, None, false);
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') {
            continue;
        }
        let (key, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let rest = rest.trim();
        match key.to_ascii_lowercase().as_str() {
            "define" => {
                let (name, value) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
                defines.push((format!("${{{name}}}"), unquote(value).to_string()));
            }
            "servername" if host.is_none() => {
                let name = expand(unquote(rest), &defines);
                host = Some(name.split(':').next().unwrap_or("").to_string());
            }
            "documentroot" if root.is_none() => root = Some(expand(unquote(rest), &defines)),
            "<virtualhost" if rest.contains(":443") => ssl = true,
            _ => {}
        }
    }
    Some((host?, PathBuf::from(root?), ssl))
}

/// Nginx server block → (first non-wildcard `server_name`, `root`, listens on 443).
pub fn parse_nginx(text: &str) -> Option<(String, PathBuf, bool)> {
    let (mut host, mut root, mut ssl) = (None, None, false);
    for line in text.lines() {
        let line = line.trim().trim_end_matches(';');
        if line.starts_with('#') {
            continue;
        }
        let (key, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        match key {
            "server_name" if host.is_none() => {
                host = rest.split_whitespace().find(|n| !n.starts_with('*')).map(String::from);
            }
            "root" if root.is_none() => root = Some(unquote(rest).to_string()),
            "listen" if rest.split_whitespace().any(|w| w.ends_with("443")) => ssl = true,
            _ => {}
        }
    }
    Some((host?, PathBuf::from(root?), ssl))
}

fn expand(value: &str, defines: &[(String, String)]) -> String {
    let mut out = value.to_string();
    for (name, replacement) in defines {
        out = out.replace(name, replacement);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // Exact text of D:\laragon\etc\apache2\sites-enabled\auto.pdf.test.conf.
    const PDF_CONF: &str = "define ROOT \"D:/laragon/www/pdf\"
define SITE \"pdf.test\"

<VirtualHost *:80>
    DocumentRoot \"${ROOT}\"
    ServerName ${SITE}
    ServerAlias *.${SITE}
    <Directory \"${ROOT}\">
        AllowOverride All
        Require all granted
    </Directory>
</VirtualHost>

<VirtualHost *:443>
    DocumentRoot \"${ROOT}\"
    ServerName ${SITE}
    ServerAlias *.${SITE}
    <Directory \"${ROOT}\">
        AllowOverride All
        Require all granted
    </Directory>

    SSLEngine on
    SSLCertificateFile      D:/laragon/etc/ssl/laragon.crt
    SSLCertificateKeyFile   D:/laragon/etc/ssl/laragon.key

</VirtualHost>
";

    #[test]
    fn define_form() {
        assert_eq!(
            parse_vhost(PDF_CONF),
            Some((String::from("pdf.test"), PathBuf::from("D:/laragon/www/pdf"), true))
        );
    }

    #[test]
    fn plain_form() {
        let text = "<VirtualHost *:80>\n  ServerName a.test:80\n  DocumentRoot \"C:/x\"\n</VirtualHost>\n";
        assert_eq!(
            parse_vhost(text),
            Some((String::from("a.test"), PathBuf::from("C:/x"), false))
        );
        assert_eq!(parse_vhost("<VirtualHost _default_:80>\n</VirtualHost>\n"), None);
    }

    #[test]
    fn nginx_form() {
        let text = "server {\n    listen 80;\n    listen 443 ssl;\n    server_name proyek-a.test *.proyek-a.test;\n    root \"D:/laragon/www/proyek-a\";\n}\n";
        assert_eq!(
            parse_nginx(text),
            Some((String::from("proyek-a.test"), PathBuf::from("D:/laragon/www/proyek-a"), true))
        );
    }
}
