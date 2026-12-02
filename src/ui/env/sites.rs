use std::fs;
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use super::super::config::{escape, unescape};
use super::paths::Kind;

const HEADER: &str = "# glint sites v1";

/// The web server that serves a site. Apache honours `.htaccess`; Nginx and FrankenPHP do not.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Web {
    #[default]
    Apache,
    Nginx,
    /// Caddy with PHP built in: no php-cgi pool, the PHP version is the one FrankenPHP embeds.
    Frankenphp,
}

impl Web {
    pub const ALL: [Self; 3] = [Self::Apache, Self::Nginx, Self::Frankenphp];

    pub fn kind(self) -> Kind {
        match self {
            Self::Apache => Kind::Apache,
            Self::Nginx => Kind::Nginx,
            Self::Frankenphp => Kind::Frankenphp,
        }
    }

    pub fn label(self) -> &'static str {
        self.kind().label()
    }

    /// The value of the web-server column in sites.tsv.
    pub fn slug(self) -> &'static str {
        self.kind().slug()
    }

    /// Settings keys of its HTTP and HTTPS ports.
    pub fn port_keys(self) -> (&'static str, &'static str) {
        match self {
            Self::Apache => ("apache_http", "apache_https"),
            Self::Nginx => ("nginx_http", "nginx_https"),
            Self::Frankenphp => ("frankenphp_http", "frankenphp_https"),
        }
    }
}

/// A reverse-proxy site: requests go to a dev server (Vite, Next, Bun, Flutter web) instead of PHP.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Proxy {
    /// `scheme://host:port` as [`normalize_target`] spells it.
    pub target: String,
    /// Send the target's `host:port` as Host instead of the site's name; for dev servers that
    /// reject hosts they do not know.
    pub rewrite_host: bool,
}

impl Proxy {
    /// (scheme, host, port) of the target.
    pub fn parts(&self) -> Option<(&str, &str, u16)> {
        let (scheme, rest) = self.target.split_once("://")?;
        let (host, port) = rest.rsplit_once(':')?;
        Some((scheme, host, port.parse().ok()?))
    }

    pub fn https(&self) -> bool {
        self.target.starts_with("https://")
    }

    /// `:5173` for a dev server on this machine, the whole target otherwise.
    pub fn short(&self) -> String {
        match self.parts() {
            Some(("http", "127.0.0.1" | "localhost", port)) => format!(":{port}"),
            _ => self.target.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Site {
    pub host: String,
    /// The document root of a PHP site; the project folder (may be empty) of a proxy site.
    pub root: PathBuf,
    /// Empty for a proxy site.
    pub php: String,
    pub ssl: bool,
    pub web: Web,
    pub proxy: Option<Proxy>,
    /// FrankenPHP worker mode (Laravel Octane's `public/frankenphp-worker.php`).
    pub worker: bool,
}

impl Site {
    /// The PHP version whose pool this site needs; `None` for a proxy site and for FrankenPHP,
    /// which runs PHP itself.
    pub fn php_pool(&self) -> Option<&str> {
        (self.proxy.is_none() && self.web != Web::Frankenphp && !self.php.is_empty()).then_some(self.php.as_str())
    }
}

/// `5173`, `:5173`, `localhost:3000`, `http://127.0.0.1:5173/` or `https://host:8443` as
/// `scheme://host:port`.
pub fn normalize_target(text: &str) -> Result<String, String> {
    let text = text.trim().trim_end_matches('/');
    if text.is_empty() {
        return Err(String::from("Enter the port or URL to forward to, e.g. 5173"));
    }
    let (scheme, rest) = match text.split_once("://") {
        Some((scheme, rest)) => (scheme.to_ascii_lowercase(), rest),
        None => (String::from("http"), text),
    };
    if scheme != "http" && scheme != "https" {
        return Err(format!("{scheme}:// is not supported; use http:// or https://"));
    }
    if rest.contains(['/', '?', '#']) {
        return Err(String::from("Forward to a host and port only, without a path"));
    }
    let rest = rest.strip_prefix(':').unwrap_or(rest);
    let (host, port) = match rest.rsplit_once(':') {
        Some((host, port)) => (host, Some(port)),
        None if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()) => ("", Some(rest)),
        None => (rest, None),
    };
    // A bare port is `localhost`, not 127.0.0.1: Vite and Flutter listen on `localhost`, which
    // is [::1] only on many machines. Apache and nginx try every address it resolves to.
    let host = if host.is_empty() { String::from("localhost") } else { host.to_ascii_lowercase() };
    if !host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-') || host.starts_with(['.', '-']) {
        return Err(format!("{host} is not a host name or IPv4 address"));
    }
    let port: u16 = match port {
        Some(port) => port.parse().ok().filter(|p| *p > 0).ok_or_else(|| format!("{port} is not a port (1-65535)"))?,
        None if scheme == "https" => 443,
        None => 80,
    };
    Ok(format!("{scheme}://{host}:{port}"))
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
        // The fifth column (web server) came later; four-column lines are Apache sites. Proxy
        // sites add two more: the target and whether the Host header is rewritten. An eighth
        // column holds options (`worker`), after an empty target for a PHP site.
        if !matches!(cols.len(), 4 | 5 | 7 | 8) {
            error = Some(format!("{}:{}: expected 4, 5, 7 or 8 columns", path.display(), line_no + 1));
            continue;
        }
        let worker = cols.get(7).is_some_and(|opts| opts.split(',').any(|o| o == "worker"));
        let proxy = match cols.get(5).map(|t| unescape(t)) {
            None => None,
            Some(target) if target.is_empty() => None,
            Some(target) => match normalize_target(&target) {
                Ok(target) => Some(Proxy { target, rewrite_host: cols[6] == "1" }),
                Err(e) => {
                    error = Some(format!("{}:{}: {e}", path.display(), line_no + 1));
                    continue;
                }
            },
        };
        let web = match cols.get(4).copied() {
            None | Some("apache") => Web::Apache,
            Some("nginx") => Web::Nginx,
            Some("frankenphp") => Web::Frankenphp,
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
            proxy,
            worker,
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
        out.push_str(site.web.slug());
        // PHP sites keep five columns, so an older glint still reads them.
        if let Some(proxy) = &site.proxy {
            out.push('\t');
            out.push_str(&escape(&proxy.target));
            out.push('\t');
            out.push(if proxy.rewrite_host { '1' } else { '0' });
        } else if site.worker {
            out.push_str("\t\t0");
        }
        if site.worker {
            out.push_str("\tworker");
        }
        out.push('\n');
    }
    fs::write(path, out).map_err(|e| format!("Could not write {}: {e}", path.display()))
}

/// Does something accept connections at a proxy target? Tries every address the host resolves to.
pub fn reachable(target: &str) -> bool {
    let proxy = Proxy { target: target.to_string(), rewrite_host: false };
    let Some((_, host, port)) = proxy.parts() else { return false };
    (host, port)
        .to_socket_addrs()
        .map(|addrs| addrs.into_iter().any(|addr| TcpStream::connect_timeout(&addr, Duration::from_millis(500)).is_ok()))
        .unwrap_or(false)
}

/// Proxy targets that refuse connections, checked on a worker every few seconds so the site
/// list can show "upstream down" without blocking a frame.
#[derive(Default)]
pub struct UpstreamProbe {
    down: Vec<String>,
    at: Option<Instant>,
    rx: Option<Receiver<Vec<String>>>,
}

impl UpstreamProbe {
    /// Takes a finished check and starts the next one when due.
    pub fn poll(&mut self, targets: Vec<String>) {
        if let Some(rx) = &self.rx {
            match rx.try_recv() {
                Ok(down) => {
                    self.down = down;
                    self.rx = None;
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => self.rx = None,
            }
        }
        if targets.is_empty() || self.at.is_some_and(|at| at.elapsed() < Duration::from_secs(3)) {
            return;
        }
        self.at = Some(Instant::now());
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(targets.into_iter().filter(|t| !reachable(t)).collect());
        });
        self.rx = Some(rx);
    }

    pub fn is_down(&self, target: &str) -> bool {
        self.down.iter().any(|t| t == target)
    }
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
            proxy: None,
            worker: false,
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
    fn proxy_roundtrip() {
        let path = temp_file("proxy");
        let sites = vec![
            Site { host: String::from("php.test"), root: PathBuf::from("D:/p"), php: String::from("8.3"), ssl: false, web: Web::Apache, proxy: None, worker: false },
            Site {
                host: String::from("vite.test"),
                root: PathBuf::from("D:/My Projects/vite app"),
                php: String::new(),
                ssl: true,
                web: Web::Nginx,
                proxy: Some(Proxy { target: String::from("http://127.0.0.1:5173"), rewrite_host: true }),
                worker: false,
            },
            Site {
                host: String::from("api.test"),
                root: PathBuf::new(),
                php: String::new(),
                ssl: false,
                web: Web::Apache,
                proxy: Some(Proxy { target: String::from("https://10.0.0.5:8443"), rewrite_host: false }),
                worker: false,
            },
        ];
        save(&path, &sites).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("php.test\tD:/p\t8.3\t0\tapache\n"), "PHP sites keep 5 columns: {text}");
        let (loaded, error) = load(&path);
        assert_eq!(error, None);
        assert_eq!(loaded, sites);
        assert_eq!(loaded[1].php_pool(), None);
        assert_eq!(loaded[0].php_pool(), Some("8.3"));
        // 4- and 5-column files still load as PHP sites; 6 columns are an error.
        fs::write(
            &path,
            "# glint sites v1\nold.test\tD:/old\t8.3\t0\nfive.test\tD:/f\t8.4\t1\tnginx\nbad.test\tD:/b\t8.4\t1\tnginx\thttp://127.0.0.1:1\n",
        )
        .unwrap();
        let (loaded, error) = load(&path);
        assert_eq!(loaded.len(), 2);
        assert!(loaded.iter().all(|s| s.proxy.is_none() && s.php_pool().is_some()));
        assert_eq!(loaded[1].web, Web::Nginx);
        assert!(error.unwrap().contains("expected 4, 5, 7 or 8 columns"));
        let _ = fs::remove_file(path);
    }

    #[test]
    fn targets() {
        for (input, want) in [
            ("5173", "http://localhost:5173"),
            (":3000", "http://localhost:3000"),
            ("127.0.0.1:5173", "http://127.0.0.1:5173"),
            ("localhost:3000/", "http://localhost:3000"),
            ("HTTP://127.0.0.1:5173/", "http://127.0.0.1:5173"),
            ("https://dev.internal:8443", "https://dev.internal:8443"),
            ("https://dev.internal", "https://dev.internal:443"),
        ] {
            assert_eq!(normalize_target(input).as_deref(), Ok(want), "{input}");
        }
        for bad in ["", "ws://127.0.0.1:1", "70000", "0", "127.0.0.1:5173/app", "a b:1", "http://x:y"] {
            assert!(normalize_target(bad).is_err(), "{bad}");
        }
        let p = Proxy { target: String::from("http://localhost:5173"), rewrite_host: false };
        assert_eq!((p.parts(), p.short(), p.https()), (Some(("http", "localhost", 5173)), String::from(":5173"), false));
        let p = Proxy { target: String::from("https://10.0.0.5:8443"), rewrite_host: false };
        assert_eq!(p.short(), "https://10.0.0.5:8443");
    }

    #[test]
    fn probe_sees_a_listener() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let up = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let down = format!("http://127.0.0.1:{free}");
        assert!(reachable(&up) && !reachable(&down));
        let mut probe = UpstreamProbe::default();
        let deadline = Instant::now() + Duration::from_secs(10);
        while probe.down.is_empty() {
            assert!(Instant::now() < deadline, "probe never answered");
            probe.poll(vec![up.clone(), down.clone()]);
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(probe.is_down(&down) && !probe.is_down(&up));
    }

    #[test]
    fn frankenphp_roundtrip() {
        let path = temp_file("frankenphp");
        let fp = |host: &str, worker: bool, proxy: Option<Proxy>| Site {
            host: host.to_string(),
            root: PathBuf::from("D:/My Projects/app/public"),
            php: String::new(),
            ssl: true,
            web: Web::Frankenphp,
            proxy,
            worker,
        };
        let sites = vec![
            fp("plain.test", false, None),
            fp("octane.test", true, None),
            fp("vite.test", false, Some(Proxy { target: String::from("http://localhost:5173"), rewrite_host: true })),
        ];
        save(&path, &sites).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("plain.test\tD:/My Projects/app/public\t\t1\tfrankenphp\n"), "{text}");
        assert!(text.contains("octane.test\tD:/My Projects/app/public\t\t1\tfrankenphp\t\t0\tworker\n"), "{text}");
        let (loaded, error) = load(&path);
        assert_eq!(error, None);
        assert_eq!(loaded, sites);
        assert!(loaded.iter().all(|s| s.php_pool().is_none()), "FrankenPHP runs its own PHP");
        // Files from before FrankenPHP still load; an unknown server is reported.
        fs::write(&path, "# glint sites v1\nold.test\tD:/old\t8.3\t0\nng.test\tD:/n\t8.4\t0\tnginx\nx.test\tD:/x\t8.4\t0\tlighttpd\n").unwrap();
        let (loaded, error) = load(&path);
        assert_eq!(loaded.iter().map(|s| (s.web, s.worker)).collect::<Vec<_>>(), [(Web::Apache, false), (Web::Nginx, false)]);
        assert!(error.unwrap().contains("unknown web server lighttpd"));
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
}
