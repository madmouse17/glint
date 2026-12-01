use std::cmp::Ordering;

use serde_json::Value;

use super::paths::Kind;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub kind: Kind,
    pub version: String,
    pub url: String,
    pub sha256: Option<String>,
    pub file: String,
}

pub fn builtin() -> Vec<Release> {
    let php = |version: &str, file: &str, url: &str, sha256: &str| Release {
        kind: Kind::Php,
        version: version.to_string(),
        url: url.to_string(),
        sha256: Some(sha256.to_string()),
        file: file.to_string(),
    };
    vec![
        php(
            "8.3.37",
            "php-8.3.37-nts-Win32-vs16-x64.zip",
            "https://windows.php.net/downloads/releases/php-8.3.37-nts-Win32-vs16-x64.zip",
            "38808a798485e1c0938dfcce7e942131415fc6c7834f83a5a85a4c4edb5539d6",
        ),
        php(
            "7.4.33",
            "php-7.4.33-nts-Win32-vc15-x64.zip",
            "https://windows.php.net/downloads/releases/archives/php-7.4.33-nts-Win32-vc15-x64.zip",
            "14ae3250d4447c8ccfc4c45a70d90adfbcd61e728d85f0be56a7ddf8f9c8aace",
        ),
        Release {
            kind: Kind::Apache,
            version: "2.4.71".to_string(),
            url: "https://www.apachelounge.com/download/VS18/binaries/httpd-2.4.71-261112-Win64-VS18.zip".to_string(),
            sha256: Some("44961a929dff16b767b3adbcea55760a942a00239b2891dc55806be34029e1fc".to_string()),
            file: "httpd-2.4.71-261112-Win64-VS18.zip".to_string(),
        },
        Release {
            kind: Kind::Mysql,
            version: "8.4.3".to_string(),
            url: "https://dev.mysql.com/get/Downloads/MySQL-8.4/mysql-8.4.3-winx64.zip".to_string(),
            sha256: None,
            file: "mysql-8.4.3-winx64.zip".to_string(),
        },
        Release {
            kind: Kind::Composer,
            version: "2.10".to_string(),
            url: "https://getcomposer.org/download/latest-stable/composer.phar".to_string(),
            sha256: None,
            file: "composer.phar".to_string(),
        },
        Release {
            kind: Kind::Mkcert,
            version: "1.4.4".to_string(),
            url: "https://github.com/FiloSottile/mkcert/releases/download/v1.4.4/mkcert-v1.4.4-windows-amd64.exe".to_string(),
            sha256: None,
            file: "mkcert-v1.4.4-windows-amd64.exe".to_string(),
        },
    ]
}

pub fn php_from_releases_json(text: &str) -> Vec<Release> {
    let Ok(root) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let Some(branches) = root.as_object() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (branch, build) in branches {
        let Some(build) = build.as_object() else { continue };
        let version = build
            .get("version")
            .and_then(Value::as_str)
            .unwrap_or(branch);
        for arch in [
            "nts-vs18-x64",
            "nts-vs17-x64",
            "nts-vs16-x64",
            "nts-vc15-x64",
        ] {
            let Some(zip) = build.get(arch).and_then(|a| a.get("zip")) else {
                continue;
            };
            let Some(path) = zip.get("path").and_then(Value::as_str) else {
                continue;
            };
            let Some(file) = path.rsplit('/').next() else { continue };
            out.push(Release {
                kind: Kind::Php,
                version: version.to_string(),
                url: format!("https://windows.php.net/downloads/releases/{path}"),
                sha256: zip
                    .get("sha256")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                file: file.to_string(),
            });
            break;
        }
    }
    out
}

pub fn merged(builtin: Vec<Release>, live: Vec<Release>) -> Vec<Release> {
    let mut out: Vec<Release> = Vec::new();
    for rel in builtin.into_iter().chain(live) {
        match out
            .iter_mut()
            .find(|r| r.kind == rel.kind && r.version == rel.version)
        {
            Some(slot) => *slot = rel,
            None => out.push(rel),
        }
    }
    out.sort_by(|a, b| {
        a.kind
            .cmp(&b.kind)
            .then_with(|| version_cmp(&b.version, &a.version))
    });
    out
}

pub fn version_cmp(a: &str, b: &str) -> Ordering {
    let mut left = a.split('.');
    let mut right = b.split('.');
    loop {
        match (left.next(), right.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) => {
                let ord = match (x.parse::<u64>(), y.parse::<u64>()) {
                    (Ok(x), Ok(y)) => x.cmp(&y),
                    _ => x.cmp(y),
                };
                if ord != Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_php_json() {
        let fixture = r#"{
            "8.3": {
                "version": "8.3.32",
                "source": {
                    "path": "php-8.3.32-src.zip",
                    "sha256": "ee56",
                    "size": 1
                },
                "ts-vs16-x64": {
                    "zip": {
                        "path": "php-8.3.32-Win32-vs16-x64.zip",
                        "sha256": "cd34",
                        "size": 1
                    }
                },
                "nts-vs16-x64": {
                    "zip": {
                        "path": "php-8.3.32-nts-Win32-vs16-x64.zip",
                        "sha256": "ab12",
                        "size": 1
                    }
                }
            },
            "7.4": {
                "version": "7.4.33",
                "nts-vc15-x64": {
                    "zip": {
                        "path": "php-7.4.33-nts-Win32-vc15-x64.zip",
                        "sha256": "ff00",
                        "size": 1
                    }
                }
            }
        }"#;
        let releases = php_from_releases_json(fixture);
        assert_eq!(releases.len(), 2);
        let php83 = releases.iter().find(|r| r.version == "8.3.32").unwrap();
        assert_eq!(
            php83.url,
            "https://windows.php.net/downloads/releases/php-8.3.32-nts-Win32-vs16-x64.zip"
        );
        assert_eq!(php83.sha256.as_deref(), Some("ab12"));
        let php74 = releases.iter().find(|r| r.version == "7.4.33").unwrap();
        assert!(php74.url.ends_with("php-7.4.33-nts-Win32-vc15-x64.zip"));
    }

    #[test]
    fn version_order() {
        assert_eq!(version_cmp("8.10.0", "8.9.1"), Ordering::Greater);
    }
}
