use std::fs;
use std::path::{Path, PathBuf};

use super::super::config::{escape, unescape};
use super::paths::Kind;

const HEADER: &str = "# glint sites v1";

/// The web server that serves a site. Apache honours `.htaccess`; Nginx does not.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Web {
    #[default]
    Apache,
    Nginx,
}

impl Web {
    pub const ALL: [Self; 2] = [Self::Apache, Self::Nginx];

    pub fn kind(self) -> Kind {
        match self {
            Self::Apache => Kind::Apache,
            Self::Nginx => Kind::Nginx,
        }
    }

    pub fn label(self) -> &'static str {
        self.kind().label()
    }

    /// Settings keys of its HTTP and HTTPS ports.
    pub fn port_keys(self) -> (&'static str, &'static str) {
        match self {
            Self::Apache => ("apache_http", "apache_https"),
            Self::Nginx => ("nginx_http", "nginx_https"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Site {
    pub host: String,
    pub root: PathBuf,
    pub php: String,
    pub ssl: bool,
    pub web: Web,
}

pub fn load(path: &Path) -> (Vec<Site>, Option<String>) {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Vec::new(), None),
        Err(e) => {
            return (
                Vec::new(),
                Some(format!("Could not read {}: {e}", path.display())),
            )
        }
    };
    let mut sites = Vec::new();
    let mut error = None;
    for (line_no, line) in text.lines().enumerate() {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        // The fifth column (web server) came later; four-column lines are Apache sites.
        if cols.len() != 4 && cols.len() != 5 {
            error = Some(format!("{}:{}: expected 4 or 5 columns", path.display(), line_no + 1));
            continue;
        }
        let web = match cols.get(4).copied() {
            None | Some("apache") => Web::Apache,
            Some("nginx") => Web::Nginx,
            Some(other) => {
                error = Some(format!("{}:{}: unknown web server {other}", path.display(), line_no + 1));
                continue;
            }
        };
        let ssl = match cols[3] {
            "0" => false,
            "1" => true,
            other => {
                error = Some(format!(
                    "{}:{}: ssl column must be 0 or 1, got {other}",
                    path.display(),
                    line_no + 1
                ));
                continue;
            }
        };
        sites.push(Site {
            host: unescape(cols[0]),
            root: PathBuf::from(unescape(cols[1])),
            php: unescape(cols[2]),
            ssl,
            web,
        });
    }
    (sites, error)
}

pub fn save(path: &Path, sites: &[Site]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Could not create {}: {e}", parent.display()))?;
    }
    let mut out = String::from(HEADER);
    out.push('\n');
    for site in sites {
        out.push_str(&escape(&site.host));
        out.push('\t');
        out.push_str(&escape(&site.root.to_string_lossy()));
        out.push('\t');
        out.push_str(&escape(&site.php));
        out.push('\t');
        out.push(if site.ssl { '1' } else { '0' });
        out.push('\t');
        out.push_str(match site.web {
            Web::Apache => "apache",
            Web::Nginx => "nginx",
        });
        out.push('\n');
    }
    fs::write(path, out).map_err(|e| format!("Could not write {}: {e}", path.display()))
}

pub fn validate_host(host: &str) -> Result<String, String> {
    let host = host.to_ascii_lowercase();
    if host.is_empty() {
        return Err(String::from("host is empty"));
    }
    if host.len() > 253 {
        return Err(String::from("host is longer than 253 characters"));
    }
    if !host.contains('.') {
        return Err(format!("{host} needs a dot, e.g. app.test"));
    }
    for label in host.split('.') {
        if label.is_empty() || label.len() > 63 {
            return Err(format!("{host} has an empty or too long label"));
        }
        if label.starts_with('-') || label.ends_with('-') {
            return Err(format!("{host} has a label starting or ending with -"));
        }
        if !label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(format!("{host} has characters outside a-z, 0-9 and -"));
        }
    }
    Ok(host)
}

/// Laravel apps serve from public/, everything else from the folder itself.
pub fn suggest_root(dir: &Path) -> PathBuf {
    if dir.join("artisan").is_file() {
        dir.join("public")
    } else {
        dir.to_path_buf()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("glint-sites-{tag}-{}.tsv", std::process::id()))
    }

    #[test]
    fn roundtrip() {
        let path = temp_file("roundtrip");
        let sites = vec![Site {
            host: String::from("pdf.test"),
            root: PathBuf::from("D:\\My Projects\\a b\tc"),
            php: String::from("8.3"),
            ssl: true,
            web: Web::Nginx,
        }];
        save(&path, &sites).unwrap();
        let (loaded, error) = load(&path);
        assert_eq!(error, None);
        assert_eq!(loaded, sites);
        // Files written before the web-server column still load, as Apache sites.
        fs::write(&path, "# glint sites v1\nold.test\tD:/old\t8.3\t0\n").unwrap();
        let (loaded, error) = load(&path);
        assert_eq!(error, None);
        assert_eq!((loaded[0].host.as_str(), loaded[0].web), ("old.test", Web::Apache));
        let _ = fs::remove_file(path);
    }

    #[test]
    fn rejects_bad_ssl_column() {
        let path = temp_file("badssl");
        fs::write(&path, "# glint sites v1\na.test\tD:/a\t8.3\t2\n").unwrap();
        let (sites, error) = load(&path);
        assert!(sites.is_empty(), "{sites:?}");
        assert!(error.unwrap().contains("ssl column"), "no error");
        let _ = fs::remove_file(path);
    }

    #[test]
    fn host_rules() {
        assert_eq!(validate_host("Pdf.Test").unwrap(), "pdf.test");
        assert!(validate_host("pdf").is_err());
        assert!(validate_host("-a.test").is_err());
        assert!(validate_host("a b.test").is_err());
        assert!(validate_host("a.test\r").is_err());
    }

    #[test]
    fn laravel_public() {
        let dir = std::env::temp_dir().join(format!("glint-laravel-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("artisan"), "").unwrap();
        assert_eq!(suggest_root(&dir), dir.join("public"));
        let _ = fs::remove_dir_all(dir);
    }
}
