use std::fs;
use std::path::{Path, PathBuf};

use super::paths::EnvPaths;
use super::sites::{Site, Web};

fn q(path: &Path) -> String {
    format!("\"{}\"", path.to_string_lossy().replace('\\', "/"))
}

fn module(name: &str) -> String {
    format!("LoadModule {name}_module \"modules/mod_{name}.so\"\n")
}

pub fn httpd_conf(server_root: &Path, paths: &EnvPaths, http: u16, https: u16, ssl: bool) -> String {
    let mut out = String::new();
    out.push_str(&format!("ServerRoot {}\n", q(server_root)));
    out.push_str("ServerName 127.0.0.1\n");
    out.push_str("Listen 127.0.0.1:");
    out.push_str(&http.to_string());
    out.push('\n');
    if ssl {
        out.push_str(&format!("Listen 127.0.0.1:{https}\n"));
    }
    out.push('\n');
    for name in [
        "authz_core",
        "authz_host",
        "dir",
        "mime",
        "log_config",
        "rewrite",
        "headers",
        "deflate",
        "filter",
        "alias",
        "env",
        "setenvif",
        "proxy",
        "proxy_fcgi",
        "proxy_balancer",
        "lbmethod_byrequests",
        "slotmem_shm",
        "access_compat",
    ] {
        out.push_str(&module(name));
    }
    if ssl {
        out.push_str(&module("socache_shmcb"));
        out.push_str(&module("ssl"));
    }
    out.push('\n');
    out.push_str("DirectoryIndex index.php index.html\n");
    out.push_str("LogLevel warn\n");
    out.push_str(&format!(
        "ErrorLog {}\n",
        q(&paths.logs().join("apache-error.log"))
    ));
    // User additions live in custom.conf, which glint never rewrites.
    out.push_str(&format!("IncludeOptional {}\n", q(&paths.conf_apache().join("custom.conf"))));
    out.push_str(&format!(
        "IncludeOptional {}\n",
        q(&paths.vhosts().join("*.conf"))
    ));
    out
}

/// php-cgi is not FPM: GENERIC plus the regex hands it a plain `C:/...` SCRIPT_FILENAME
/// (the default FPM mode sends `proxy:...`, and GENERIC alone `/C:/...`; both give
/// "No input file specified"). The trailing `/` keeps the drive letter out of the URL host.
fn php_block(balancer: &str) -> String {
    format!(
        r#"    <FilesMatch \.php$>
        SetHandler "proxy:balancer://{balancer}/"
        ProxyFCGIBackendType GENERIC
        ProxyFCGISetEnvIf "reqenv('SCRIPT_FILENAME') =~ m#^/?(.*)$#" SCRIPT_FILENAME "$1"
    </FilesMatch>
"#
    )
}

fn balancer_block(balancer: &str, php_ports: &[u16]) -> String {
    let mut out = format!("    <Proxy \"balancer://{balancer}/\">\n");
    for port in php_ports {
        out.push_str(&format!(
            "        BalancerMember \"fcgi://127.0.0.1:{port}\"\n"
        ));
    }
    out.push_str("        ProxySet lbmethod=byrequests\n    </Proxy>\n");
    out
}

fn ssl_vhost(
    site: &Site,
    cert: &Path,
    key: &Path,
    php_ports: &[u16],
    https: u16,
    logs: &Path,
    custom: &Path,
) -> String {
    let mut out = format!("<VirtualHost *:{https}>\n");
    out.push_str(&format!("    ServerName {}\n", site.host));
    out.push_str(&format!("    DocumentRoot {}\n", q(&site.root)));
    out.push_str(&format!(
        "    <Directory {}>
        Options Indexes FollowSymLinks
        AllowOverride All
        Require all granted
    </Directory>\n",
        q(&site.root)
    ));
    out.push_str(&format!(
        "    SSLEngine on\n    SSLCertificateFile {}\n    SSLCertificateKeyFile {}\n",
        q(cert),
        q(key)
    ));
    out.push_str(&super::framework::apache_guard(&site.root));
    out.push_str(&balancer_block(&balancer_name(&site.php), php_ports));
    out.push_str(&php_block(&balancer_name(&site.php)));
    out.push_str(&format!(
        "    ErrorLog {}\n    CustomLog {} common\n</VirtualHost>\n",
        q(&logs.join(format!("{}-ssl-error.log", site.host))),
        q(&logs.join(format!("{}-ssl-access.log", site.host)))
    ));
    out = out.replace("</VirtualHost>\n", &format!("    IncludeOptional {}\n</VirtualHost>\n", q(custom)));
    out
}

fn balancer_name(php: &str) -> String {
    let mut parts = php.split('.');
    let major = parts.next().unwrap_or("");
    let minor = parts.next().unwrap_or("");
    format!("php{major}{minor}")
}

pub fn vhost_conf(
    site: &Site,
    php_ports: &[u16],
    http: u16,
    https: u16,
    cert: Option<(&Path, &Path)>,
    logs: &Path,
    custom: &Path,
) -> String {
    let balancer = balancer_name(&site.php);
    let mut out = format!("<VirtualHost *:{http}>\n");
    out.push_str(&format!("    ServerName {}\n", site.host));
    out.push_str(&format!("    DocumentRoot {}\n", q(&site.root)));
    out.push_str(&format!(
        "    <Directory {}>
        Options Indexes FollowSymLinks
        AllowOverride All
        Require all granted
        <FilesMatch \"^\\.htaccess$|^\\.git$|^\\.user\\.ini$\">
            Require all denied
        </FilesMatch>
    </Directory>\n",
        q(&site.root)
    ));
    out.push_str(&super::framework::apache_guard(&site.root));
    out.push_str(&balancer_block(&balancer, php_ports));
    out.push_str(&php_block(&balancer));
    out.push_str(&format!(
        "    ErrorLog {}\n    CustomLog {} common\n    IncludeOptional {}\n</VirtualHost>\n",
        q(&logs.join(format!("{}-error.log", site.host))),
        q(&logs.join(format!("{}-access.log", site.host))),
        q(custom)
    ));
    if site.ssl {
        if let Some((cert, key)) = cert {
            out.push('\n');
            out.push_str(&ssl_vhost(site, cert, key, php_ports, https, logs, custom));
        }
    }
    out
}

/// `vhosts\custom\<host>.conf`: the user's additions to one site, included inside its vhosts.
pub fn custom_vhost(paths: &EnvPaths, host: &str) -> PathBuf {
    paths.vhosts().join("custom").join(format!("{host}.conf"))
}

/// Rewrite httpd.conf and every vhost, deleting vhosts for removed sites.
pub fn write_all(
    server_root: &Path,
    paths: &EnvPaths,
    sites: &[Site],
    php_ports: impl Fn(&str) -> Vec<u16>,
    http: u16,
    https: u16,
    cert: impl Fn(&str) -> Option<(PathBuf, PathBuf)>,
) -> Result<(), String> {
    // Sites served by Nginx get no vhost here.
    let sites: Vec<&Site> = sites.iter().filter(|s| s.web == Web::Apache).collect();
    let logs = paths.logs();
    let vhosts = paths.vhosts();
    fs::create_dir_all(&logs).map_err(|e| format!("Could not create {}: {e}", logs.display()))?;
    fs::create_dir_all(&vhosts)
        .map_err(|e| format!("Could not create {}: {e}", vhosts.display()))?;

    let ssl = sites
        .iter()
        .any(|site| site.ssl && cert(&site.host).is_some());
    let conf_dir = paths.conf_apache();
    fs::create_dir_all(&conf_dir)
        .map_err(|e| format!("Could not create {}: {e}", conf_dir.display()))?;
    fs::write(
        conf_dir.join("httpd.conf"),
        httpd_conf(server_root, paths, http, https, ssl),
    )
    .map_err(|e| format!("Could not write httpd.conf: {e}"))?;

    for site in &sites {
        let own = cert(&site.host);
        let cert_refs = own
            .as_ref()
            .map(|(cert, key)| (cert.as_path(), key.as_path()));
        fs::write(
            vhosts.join(format!("{}.conf", site.host)),
            vhost_conf(
                site,
                &php_ports(&site.php),
                http,
                https,
                cert_refs,
                &logs,
                &custom_vhost(paths, &site.host),
            ),
        )
        .map_err(|e| format!("Could not write vhost {}: {e}", site.host))?;
    }

    if let Ok(entries) = fs::read_dir(&vhosts) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("conf") {
                continue;
            }
            let Some(host) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if !sites.iter().any(|site| site.host == host) {
                let _ = fs::remove_file(&path);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site(root: &str) -> Site {
        Site {
            host: String::from("pdf.test"),
            root: PathBuf::from(root),
            php: String::from("8.3"),
            ssl: false,
            web: Web::Apache,
        }
    }

    fn logs() -> PathBuf {
        PathBuf::from("D:/g/logs")
    }

    #[test]
    fn paths_quoted() {
        let out = vhost_conf(
            &site("D:\\My Projects\\a b"),
            &[9930],
            8080,
            8443,
            None,
            &logs(),
            Path::new("D:/g/custom/x.conf"),
        );
        assert!(out.contains("DocumentRoot \"D:/My Projects/a b\""), "{out}");
        assert!(out.contains("<Directory \"D:/My Projects/a b\">"), "{out}");
    }

    #[test]
    fn balancer_members() {
        let out = vhost_conf(&site("D:/g/site"), &[9930, 9931], 8080, 8443, None, &logs(), Path::new("D:/g/custom/x.conf"));
        assert_eq!(out.matches("BalancerMember").count(), 2, "{out}");
        assert!(out.contains("SetHandler \"proxy:balancer://php83/\""), "{out}");
        assert!(out.contains("<Proxy \"balancer://php83/\">"), "{out}");
        assert!(out.contains("ProxyFCGIBackendType GENERIC"), "{out}");
        assert!(out.contains("    IncludeOptional \"D:/g/custom/x.conf\"\n</VirtualHost>"), "{out}");
        let main = httpd_conf(Path::new("D:/a"), &EnvPaths::new("D:\\g"), 8080, 8443, false);
        let custom = main.find("custom.conf").unwrap();
        assert!(custom < main.find("vhosts/*.conf").unwrap(), "{main}");
    }

    #[test]
    fn ssl_vhost_has_balancer_and_no_if() {
        let mut site = site("D:/g/site");
        site.ssl = true;
        let cert = PathBuf::from("D:/g/certs/pdf.test.pem");
        let key = PathBuf::from("D:/g/certs/pdf.test-key.pem");
        let out = vhost_conf(
            &site,
            &[9930],
            8080,
            8443,
            Some((&cert, &key)),
            &logs(),
            Path::new("D:/g/custom/x.conf"),
        );
        let ssl = out.split("*:8443").nth(1).expect("ssl vhost");
        assert_eq!(ssl.matches("BalancerMember").count(), 1, "{out}");
        assert!(!out.contains("<If "), "{out}");
    }

    #[test]
    fn no_ssl_block_without_cert() {
        let mut site = site("D:/g/site");
        site.ssl = true;
        let out = vhost_conf(&site, &[9930], 8080, 8443, None, &logs(), Path::new("D:/g/custom/x.conf"));
        assert!(!out.contains("*:8443"), "{out}");
    }
}
