use std::fs;
use std::path::{Path, PathBuf};

use super::paths::EnvPaths;
use super::sites::{Proxy, Site, Web};

fn q(path: &Path) -> String {
    format!("\"{}\"", path.to_string_lossy().replace('\\', "/"))
}

fn module(name: &str) -> String {
    format!("LoadModule {name}_module \"modules/mod_{name}.so\"\n")
}

/// A system httpd on Linux/macOS: modules come from its own dir (absolute paths), and
/// glint's config dir is the ServerRoot because the system one is not writable.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UnixLayout {
    /// `apps/apache-<ver>/modules`, a link to the distro's module dir.
    pub modules: PathBuf,
    /// PidFile, DefaultRuntimeDir and mutexes (httpd would use /run/apache2 otherwise).
    pub run: PathBuf,
    /// Module names whose `mod_<name>.so` exists in `modules`.
    pub available: Vec<String>,
}

impl UnixLayout {
    pub fn detect(server_root: &Path, paths: &EnvPaths) -> Self {
        let modules = server_root.join("modules");
        let available = fs::read_dir(&modules)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                name.strip_prefix("mod_")?.strip_suffix(".so").map(str::to_string)
            })
            .collect();
        Self { modules, run: run_dir(paths), available }
    }

    fn has(&self, name: &str) -> bool {
        self.available.iter().any(|m| m == name)
    }

    /// Wrapped in `<IfModule !x_module>`: Debian builds `log_config` and `unixd` in, and
    /// loading a built-in module again is an error.
    fn load(&self, name: &str) -> String {
        format!(
            "<IfModule !{name}_module>\n    LoadModule {name}_module {}\n</IfModule>\n",
            q(&self.modules.join(format!("mod_{name}.so")))
        )
    }

    /// One MPM: event, else prefork, else worker; none when the MPM is built in.
    fn mpm(&self) -> String {
        let Some(mpm) = ["mpm_event", "mpm_prefork", "mpm_worker"].into_iter().find(|m| self.has(m)) else {
            return String::new();
        };
        format!(
            "<IfModule !mpm_event_module>\n<IfModule !mpm_prefork_module>\n<IfModule !mpm_worker_module>\n    LoadModule {mpm}_module {}\n</IfModule>\n</IfModule>\n</IfModule>\n",
            q(&self.modules.join(format!("mod_{mpm}.so")))
        )
    }
}

/// `<root>/run/apache`.
pub fn run_dir(paths: &EnvPaths) -> PathBuf {
    paths.root.join("run").join("apache")
}

/// Modules every config loads; on Unix the ones marked required are loaded even when the
/// file is missing, so httpd -t names what is wrong.
const MODULES: [(&str, bool); 19] = [
    ("authz_core", true),
    ("authz_host", false),
    ("dir", true),
    ("mime", true),
    ("log_config", true),
    ("rewrite", true),
    ("headers", false),
    ("deflate", false),
    ("filter", false),
    ("alias", false),
    ("env", false),
    ("setenvif", false),
    ("proxy", true),
    ("proxy_fcgi", true),
    // Proxy sites; `ProxyPass ... upgrade=websocket` (2.4.47+) needs no mod_proxy_wstunnel.
    ("proxy_http", false),
    ("proxy_balancer", false),
    ("lbmethod_byrequests", false),
    ("slotmem_shm", false),
    ("access_compat", false),
];

/// A small `mime.types` for Unix: system httpd builds look for one under their own root.
pub const MIME_TYPES: &str = "\
text/html html htm
text/css css
text/javascript js mjs
application/json json map
application/xml xml
text/plain txt
text/csv csv
image/png png
image/jpeg jpg jpeg
image/gif gif
image/svg+xml svg
image/webp webp
image/avif avif
image/x-icon ico
font/woff woff
font/woff2 woff2
font/ttf ttf
application/pdf pdf
application/zip zip
application/wasm wasm
video/mp4 mp4
audio/mpeg mp3
";

/// `unix`: `None` for Apache Lounge on Windows (modules relative to its own root, php-cgi
/// pools), `Some` for a system httpd on Linux/macOS (php-fpm). `ssl` listens on `https`;
/// `tls_upstream` (a proxy site forwards to `https://`) loads mod_ssl without listening.
pub fn httpd_conf(server_root: &Path, paths: &EnvPaths, http: u16, https: u16, ssl: bool, tls_upstream: bool, unix: Option<&UnixLayout>) -> String {
    let mut out = String::new();
    let root = match unix {
        Some(_) => paths.conf_apache(),
        None => server_root.to_path_buf(),
    };
    out.push_str(&format!("ServerRoot {}\n", q(&root)));
    out.push_str("ServerName 127.0.0.1\n");
    out.push_str("Listen 127.0.0.1:");
    out.push_str(&http.to_string());
    out.push('\n');
    if ssl {
        out.push_str(&format!("Listen 127.0.0.1:{https}\n"));
    }
    out.push('\n');
    match unix {
        None => {
            for (name, _) in MODULES {
                out.push_str(&module(name));
            }
            if ssl || tls_upstream {
                out.push_str(&module("socache_shmcb"));
                out.push_str(&module("ssl"));
            }
        }
        Some(layout) => {
            out.push_str(&layout.mpm());
            out.push_str(&layout.load("unixd"));
            for (name, required) in MODULES {
                // php-fpm needs no balancer: one master per version manages its workers.
                if matches!(name, "proxy_balancer" | "lbmethod_byrequests" | "slotmem_shm") {
                    continue;
                }
                if required || layout.has(name) {
                    out.push_str(&layout.load(name));
                }
            }
            if ssl || tls_upstream {
                out.push_str(&layout.load("socache_shmcb"));
                out.push_str(&layout.load("ssl"));
            }
            out.push_str(&format!("PidFile {}\n", q(&layout.run.join("httpd.pid"))));
            out.push_str(&format!("DefaultRuntimeDir {}\n", q(&layout.run)));
            out.push_str(&format!("Mutex default:{}\n", layout.run.to_string_lossy()));
            out.push_str(&format!("TypesConfig {}\n", q(&paths.conf_apache().join("mime.types"))));
        }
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

/// php-fpm (Linux/macOS): one master per version on the first port of its range. FPM reads
/// the `proxy:fcgi://` SCRIPT_FILENAME mod_proxy_fcgi sends by default.
fn fpm_block(port: u16) -> String {
    format!(
        r#"    <FilesMatch \.php$>
        SetHandler "proxy:fcgi://127.0.0.1:{port}"
    </FilesMatch>
"#
    )
}

/// The PHP handler of a vhost: the php-cgi balancer (Windows) or php-fpm (Unix).
fn php_handler(php: &str, php_ports: &[u16], fpm: bool) -> String {
    if fpm {
        return fpm_block(php_ports.first().copied().unwrap_or(0));
    }
    let balancer = balancer_name(php);
    let mut out = balancer_block(&balancer, php_ports);
    out.push_str(&php_block(&balancer));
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
    fpm: bool,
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
    out.push_str(&php_handler(&site.php, php_ports, fpm));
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

/// A proxy site's vhost: everything, WebSocket upgrades included, goes to the target. No
/// document root, no framework guard, no PHP.
fn proxy_vhost(site: &Site, proxy: &Proxy, port: u16, tls: Option<(&Path, &Path)>, logs: &Path, custom: &Path) -> String {
    let mut out = format!("<VirtualHost *:{port}>\n    ServerName {}\n", site.host);
    if let Some((cert, key)) = tls {
        out.push_str(&format!("    SSLEngine on\n    SSLCertificateFile {}\n    SSLCertificateKeyFile {}\n", q(cert), q(key)));
    }
    out.push_str("    ProxyRequests Off\n");
    out.push_str(&format!("    ProxyPreserveHost {}\n", if proxy.rewrite_host { "Off" } else { "On" }));
    // HMR sockets sit idle for long; `nocanon` + NoDecode pass `/@fs/D:/...` paths untouched.
    out.push_str("    ProxyTimeout 86400\n    AllowEncodedSlashes NoDecode\n");
    if proxy.https() {
        // A dev server's own certificate is rarely one Apache trusts.
        out.push_str("    SSLProxyEngine on\n    SSLProxyVerify none\n    SSLProxyCheckPeerCN off\n    SSLProxyCheckPeerName off\n    SSLProxyCheckPeerExpire off\n");
    }
    // mod_proxy_http adds X-Forwarded-For, -Host and -Server itself.
    out.push_str(&format!(
        "    <IfModule headers_module>\n        RequestHeader set X-Forwarded-Proto \"{}\"\n    </IfModule>\n",
        if tls.is_some() { "https" } else { "http" }
    ));
    // retry=0: a dev server started after Apache is reached at once, not 60 s later.
    out.push_str(&format!(
        "    ProxyPass / {t}/ retry=0 upgrade=websocket nocanon\n    ProxyPassReverse / {t}/\n",
        t = proxy.target
    ));
    let suffix = if tls.is_some() { "-ssl" } else { "" };
    out.push_str(&format!(
        "    ErrorLog {}\n    CustomLog {} common\n    IncludeOptional {}\n</VirtualHost>\n",
        q(&logs.join(format!("{}{suffix}-error.log", site.host))),
        q(&logs.join(format!("{}{suffix}-access.log", site.host))),
        q(custom)
    ));
    out
}

pub fn vhost_conf(
    site: &Site,
    php_ports: &[u16],
    http: u16,
    https: u16,
    cert: Option<(&Path, &Path)>,
    logs: &Path,
    custom: &Path,
    fpm: bool,
) -> String {
    if let Some(proxy) = &site.proxy {
        let mut out = proxy_vhost(site, proxy, http, None, logs, custom);
        if let (true, Some(tls)) = (site.ssl, cert) {
            out.push('\n');
            out.push_str(&proxy_vhost(site, proxy, https, Some(tls), logs, custom));
        }
        return out;
    }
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
    out.push_str(&php_handler(&site.php, php_ports, fpm));
    out.push_str(&format!(
        "    ErrorLog {}\n    CustomLog {} common\n    IncludeOptional {}\n</VirtualHost>\n",
        q(&logs.join(format!("{}-error.log", site.host))),
        q(&logs.join(format!("{}-access.log", site.host))),
        q(custom)
    ));
    if site.ssl {
        if let Some((cert, key)) = cert {
            out.push('\n');
            out.push_str(&ssl_vhost(site, cert, key, php_ports, https, logs, custom, fpm));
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
    unix: Option<&UnixLayout>,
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
    if let Some(layout) = unix {
        fs::create_dir_all(&layout.run).map_err(|e| format!("Could not create {}: {e}", layout.run.display()))?;
        fs::write(conf_dir.join("mime.types"), MIME_TYPES).map_err(|e| format!("Could not write mime.types: {e}"))?;
    }
    let tls_upstream = sites.iter().any(|site| site.proxy.as_ref().is_some_and(Proxy::https));
    fs::write(
        conf_dir.join("httpd.conf"),
        httpd_conf(server_root, paths, http, https, ssl, tls_upstream, unix),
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
                &site.php_pool().map(&php_ports).unwrap_or_default(),
                http,
                https,
                cert_refs,
                &logs,
                &custom_vhost(paths, &site.host),
                unix.is_some(),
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
            proxy: None,
            worker: false,
        }
    }

    fn logs() -> PathBuf {
        PathBuf::from("D:/g/logs")
    }

    fn proxy_site(target: &str, rewrite_host: bool, ssl: bool) -> Site {
        Site {
            host: String::from("vite.test"),
            root: PathBuf::from("D:/p/vite"),
            php: String::new(),
            ssl,
            web: Web::Apache,
            proxy: Some(Proxy { target: target.to_string(), rewrite_host }),
            worker: false,
        }
    }

    #[test]
    fn proxy_vhost_http_and_https() {
        let cert = PathBuf::from("D:/g/certs/vite.test/cert.pem");
        let key = PathBuf::from("D:/g/certs/vite.test/key.pem");
        let site = proxy_site("http://127.0.0.1:5173", false, true);
        let out = vhost_conf(&site, &[], 8080, 8443, Some((&cert, &key)), &logs(), Path::new("D:/g/custom/vite.test.conf"), false);
        assert_eq!(out.matches("<VirtualHost").count(), 2, "{out}");
        let (http, https) = out.split_once("<VirtualHost *:8443>").expect("https vhost");
        for block in [http, https] {
            assert!(block.contains("    ProxyPass / http://127.0.0.1:5173/ retry=0 upgrade=websocket nocanon\n"), "{block}");
            assert!(block.contains("    ProxyPassReverse / http://127.0.0.1:5173/\n"), "{block}");
            assert!(block.contains("    ProxyPreserveHost On\n"), "{block}");
            assert!(block.contains("ProxyRequests Off"), "{block}");
            assert!(block.contains("IncludeOptional \"D:/g/custom/vite.test.conf\""), "{block}");
            assert!(!block.contains("DocumentRoot") && !block.contains("<Directory") && !block.contains("FilesMatch"), "{block}");
            assert!(!block.contains("balancer") && !block.contains("fcgi") && !block.contains("SSLProxyEngine"), "{block}");
        }
        assert!(http.contains("RequestHeader set X-Forwarded-Proto \"http\""), "{http}");
        assert!(!http.contains("SSLEngine"), "{http}");
        assert!(https.contains("RequestHeader set X-Forwarded-Proto \"https\""), "{https}");
        assert!(https.contains("SSLEngine on\n    SSLCertificateFile \"D:/g/certs/vite.test/cert.pem\""), "{https}");
        assert!(https.contains("vite.test-ssl-access.log"), "{https}");
        // Without a certificate the site stays HTTP-only.
        let no_cert = vhost_conf(&site, &[], 8080, 8443, None, &logs(), Path::new("D:/g/c.conf"), false);
        assert_eq!(no_cert.matches("<VirtualHost").count(), 1, "{no_cert}");
    }

    #[test]
    fn proxy_vhost_rewrites_host_and_trusts_any_upstream_cert() {
        let out = vhost_conf(&proxy_site("https://10.0.0.5:8443", true, false), &[], 8080, 8443, None, &logs(), Path::new("D:/g/c.conf"), true);
        assert!(out.contains("    ProxyPreserveHost Off\n"), "{out}");
        assert!(out.contains("    ProxyPass / https://10.0.0.5:8443/ retry=0 upgrade=websocket nocanon\n"), "{out}");
        assert!(out.contains("SSLProxyEngine on\n    SSLProxyVerify none\n"), "{out}");
        assert!(!out.contains("SSLEngine on"), "{out}");
        let paths = EnvPaths::new("D:\\g");
        // An https:// upstream loads mod_ssl without listening on the HTTPS port.
        let main = httpd_conf(Path::new("D:/a"), &paths, 8080, 8443, false, true, None);
        assert!(main.contains("LoadModule ssl_module") && !main.contains("Listen 127.0.0.1:8443"), "{main}");
        assert!(main.contains("LoadModule proxy_http_module \"modules/mod_proxy_http.so\""), "{main}");
        assert!(main.contains("LoadModule headers_module"), "{main}");
        let debian = layout(&["proxy", "proxy_fcgi", "proxy_http", "headers"]);
        let unix = httpd_conf(Path::new("/g/apps/apache-2.4.58"), &EnvPaths::new("/g"), 8080, 8443, false, false, Some(&debian));
        assert!(unix.contains("    LoadModule proxy_http_module \"/g/apps/apache-2.4.58/modules/mod_proxy_http.so\"\n"), "{unix}");
        let bare = httpd_conf(Path::new("/x"), &EnvPaths::new("/g"), 8080, 8443, false, false, Some(&layout(&["proxy"])));
        assert!(!bare.contains("proxy_http"), "optional on Unix: {bare}");
    }

    #[test]
    fn write_all_skips_php_pool_for_proxy_sites() {
        let root = std::env::temp_dir().join(format!("glint-apache-proxy-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let paths = EnvPaths::new(root.to_str().unwrap());
        let asked = std::cell::RefCell::new(Vec::new());
        let sites = vec![proxy_site("http://127.0.0.1:5173", false, false), site("D:/g/site")];
        write_all(Path::new("D:/a"), &paths, &sites, |v| { asked.borrow_mut().push(v.to_string()); vec![9930] }, 8080, 8443, |_| None, None).unwrap();
        assert_eq!(*asked.borrow(), vec![String::from("8.3")]);
        let vhost = fs::read_to_string(paths.vhosts().join("vite.test.conf")).unwrap();
        assert!(vhost.contains("ProxyPass / http://127.0.0.1:5173/"), "{vhost}");
        let _ = fs::remove_dir_all(root);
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
            false,
        );
        assert!(out.contains("DocumentRoot \"D:/My Projects/a b\""), "{out}");
        assert!(out.contains("<Directory \"D:/My Projects/a b\">"), "{out}");
    }

    #[test]
    fn balancer_members() {
        let out = vhost_conf(&site("D:/g/site"), &[9930, 9931], 8080, 8443, None, &logs(), Path::new("D:/g/custom/x.conf"), false);
        assert_eq!(out.matches("BalancerMember").count(), 2, "{out}");
        assert!(out.contains("SetHandler \"proxy:balancer://php83/\""), "{out}");
        assert!(out.contains("<Proxy \"balancer://php83/\">"), "{out}");
        assert!(out.contains("ProxyFCGIBackendType GENERIC"), "{out}");
        assert!(out.contains("    IncludeOptional \"D:/g/custom/x.conf\"\n</VirtualHost>"), "{out}");
        let main = httpd_conf(Path::new("D:/a"), &EnvPaths::new("D:\\g"), 8080, 8443, false, false, None);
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
            false,
        );
        let ssl = out.split("*:8443").nth(1).expect("ssl vhost");
        assert_eq!(ssl.matches("BalancerMember").count(), 1, "{out}");
        assert!(!out.contains("<If "), "{out}");
    }

    #[test]
    fn no_ssl_block_without_cert() {
        let mut site = site("D:/g/site");
        site.ssl = true;
        let out = vhost_conf(&site, &[9930], 8080, 8443, None, &logs(), Path::new("D:/g/custom/x.conf"), false);
        assert!(!out.contains("*:8443"), "{out}");
    }

    fn layout(available: &[&str]) -> UnixLayout {
        UnixLayout {
            modules: PathBuf::from("/g/apps/apache-2.4.58/modules"),
            run: PathBuf::from("/g/run/apache"),
            available: available.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn unix_httpd_conf() {
        let paths = EnvPaths::new("/g");
        let debian = layout(&["mpm_event", "mpm_prefork", "proxy", "proxy_fcgi", "rewrite", "headers", "ssl", "socache_shmcb"]);
        let main = httpd_conf(Path::new("/g/apps/apache-2.4.58"), &paths, 8080, 8443, true, false, Some(&debian));
        assert!(main.starts_with("ServerRoot \"/g/conf/apache\"\n"), "{main}");
        assert!(main.contains("LoadModule mpm_event_module \"/g/apps/apache-2.4.58/modules/mod_mpm_event.so\""), "{main}");
        assert_eq!(main.matches("LoadModule mpm_").count(), 1, "one MPM: {main}");
        assert!(main.contains("<IfModule !mpm_prefork_module>"), "{main}");
        assert!(main.contains("<IfModule !log_config_module>\n    LoadModule log_config_module \"/g/apps/apache-2.4.58/modules/mod_log_config.so\"\n</IfModule>\n"), "{main}");
        assert!(main.contains("<IfModule !unixd_module>"), "{main}");
        assert!(main.contains("LoadModule headers_module"), "{main}");
        assert!(!main.contains("access_compat"), "optional and missing: {main}");
        assert!(!main.contains("proxy_balancer") && !main.contains("slotmem_shm"), "{main}");
        assert!(main.contains("LoadModule ssl_module"), "{main}");
        assert!(main.contains("PidFile \"/g/run/apache/httpd.pid\"\nDefaultRuntimeDir \"/g/run/apache\"\nMutex default:/g/run/apache\n"), "{main}");
        assert!(main.contains("TypesConfig \"/g/conf/apache/mime.types\""), "{main}");
        assert!(!main.contains("\"modules/"), "no relative module path: {main}");
        let mac = httpd_conf(Path::new("/g/apps/apache-2.4.66"), &paths, 8080, 8443, false, false, Some(&layout(&["mpm_prefork", "mpm_worker"])));
        assert!(mac.contains("LoadModule mpm_prefork_module"), "{mac}");
        assert!(!mac.contains("LoadModule ssl_module"), "{mac}");
        let built_in = httpd_conf(Path::new("/x"), &paths, 8080, 8443, false, false, Some(&layout(&[])));
        assert!(!built_in.contains("LoadModule mpm_"), "static MPM: {built_in}");
        let win = httpd_conf(Path::new("D:/a"), &EnvPaths::new("D:\\g"), 8080, 8443, false, false, None);
        assert!(win.contains("LoadModule proxy_balancer_module \"modules/mod_proxy_balancer.so\"") && !win.contains("PidFile"), "{win}");
    }

    #[test]
    fn fpm_vhost() {
        let mut site = site("/home/u/site");
        site.ssl = true;
        let cert = PathBuf::from("/g/certs/pdf.test/cert.pem");
        let key = PathBuf::from("/g/certs/pdf.test/key.pem");
        let out = vhost_conf(&site, &[9930], 8080, 8443, Some((&cert, &key)), Path::new("/g/logs"), Path::new("/g/custom/x.conf"), true);
        assert_eq!(out.matches("SetHandler \"proxy:fcgi://127.0.0.1:9930\"").count(), 2, "{out}");
        assert!(!out.contains("Balancer") && !out.contains("GENERIC"), "{out}");
        assert!(MIME_TYPES.contains("text/css css") && MIME_TYPES.contains("application/wasm wasm"));
    }
}