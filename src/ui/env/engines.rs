//! Every engine glint can install, as one table. The Environment page, the Ports card,
//! stack start/stop, shims, the detail view and file-name inference all iterate it, so a
//! new engine is a new row here and (for a new kind of lifecycle) one `Run` variant.

use std::path::{Path, PathBuf};

use super::paths::Kind;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Web,
    Php,
    Database,
    Cache,
    Mail,
    Runtime,
    Tool,
}

impl Group {
    pub const ALL: [Self; 7] = [Self::Web, Self::Php, Self::Database, Self::Cache, Self::Mail, Self::Runtime, Self::Tool];

    pub fn label(self) -> &'static str {
        match self {
            Self::Web => "Web servers",
            Self::Php => "PHP",
            Self::Database => "Databases",
            Self::Cache => "Cache & queues",
            Self::Mail => "Mail",
            Self::Runtime => "Runtimes & SDKs",
            Self::Tool => "Tools",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trust {
    /// Built and published by the project itself.
    Official,
    /// A maintained third-party build; the UI says so.
    Community,
}

/// A release known without the network (the fallback when an index cannot be read).
pub struct Pin {
    pub version: &'static str,
    pub url: &'static str,
    pub sha256: Option<&'static str>,
}

/// Where the full version list comes from.
pub enum Index {
    /// No index: pinned releases, a typed version (when `Source::url` is set) or a local file.
    None,
    /// `releases.json` of windows.php.net plus its `archives/` listing.
    PhpWindows,
    /// GitHub releases; `tag` maps a version to its tag, e.g. `v{v}`.
    Github { repo: &'static str, tag: &'static str },
    /// `https://nodejs.org/dist/index.json`; `files` is the entry that must be listed.
    Node { files: &'static str },
    /// Any page or JSON text: every `prefix<middle>suffix` whose middle starts with a version
    /// and contains `must`. `{m}` in `Source::url` is the middle.
    Scan { url: &'static str, prefix: &'static str, suffix: &'static str, must: &'static str },
    /// MariaDB downloads REST API (majors, then the releases of each supported major).
    Mariadb { file_suffix: &'static str },
    /// `https://go.dev/dl/?mode=json&include=all`.
    Go { os: &'static str, arch: &'static str },
    /// A JSON object holding an array of version strings (NuGet flat container).
    JsonList { url: &'static str, key: &'static str },
    /// Flutter's `releases_<os>.json`: stable-channel archives with their sha256. `arch` is the
    /// entry's `dart_sdk_arch` (`x64`, `arm64`): the macOS file lists both.
    Flutter { url: &'static str, arch: &'static str },
    /// Eclipse Temurin through api.adoptium.net: every GA build of every feature release.
    Temurin { os: &'static str, arch: &'static str },
    /// `https://static.rust-lang.org/manifests.txt`: rustup toolchains (channels and releases).
    Rust,
    /// `https://ziglang.org/download/index.json`: tarball and sha256 of `target` per release.
    Zig { target: &'static str },
}

/// One (os, arch) build of an engine. `url` placeholders: `{v}` version, `{mm}` major.minor,
/// `{tag}` GitHub tag, `{m}` the `Scan` middle.
pub struct Source {
    pub os: &'static str,
    pub arch: &'static str,
    pub trust: Trust,
    pub index: Index,
    pub url: &'static str,
    /// Fallback URL patterns (archives of older patch releases), tried in order.
    pub mirrors: &'static [&'static str],
    pub pins: &'static [Pin],
    /// More archives of the same release, unpacked into the same dir (static PHP: the CLI
    /// next to php-fpm). Same placeholders as `url`.
    pub parts: &'static [&'static str],
    /// Limits worth telling the user ("community build", "needs libaio", ...).
    pub note: &'static str,
    /// Extra tag for a version: nginx stable/mainline.
    pub tagger: Option<fn(&str) -> Option<&'static str>>,
}

pub struct Shim {
    pub name: &'static str,
    /// Path inside the install dir, `/`-separated. No extension means "the executable"
    /// (`.exe` on Windows); an extension is kept as written (`npm.cmd`, `composer.phar`).
    pub path: &'static str,
    /// Run through the active version of this kind (Composer through PHP).
    pub via: Option<Kind>,
    /// Fixed leading arguments (`corepack pnpm ...`).
    pub args: &'static [&'static str],
}

pub struct Port {
    /// Settings key, e.g. `nginx_http`.
    pub key: &'static str,
    pub label: &'static str,
    pub default: u16,
}

pub enum Stop {
    /// Kill the process tree.
    Kill,
    /// Run a command of the same install dir (templated like `Simple::args`), then wait.
    Cmd { exe: &'static str, args: &'static [&'static str] },
}

/// What a templated service needs to know. Placeholders: `{dir}` install dir, `{data}` its
/// data dir, `{conf}` its config dir, `{logs}`, `{port:<key>}`.
pub struct Ctx {
    pub dir: PathBuf,
    pub data: PathBuf,
    pub conf: PathBuf,
    pub logs: PathBuf,
    pub ports: Vec<(&'static str, u16)>,
}

impl Ctx {
    pub fn port(&self, key: &str) -> u16 {
        self.ports.iter().find(|(k, _)| *k == key).map_or(0, |(_, p)| *p)
    }

    pub fn expand(&self, template: &str) -> String {
        let mut out = template
            .replace("{dir}", &self.dir.to_string_lossy())
            .replace("{data}", &self.data.to_string_lossy())
            .replace("{conf}", &self.conf.to_string_lossy())
            .replace("{logs}", &self.logs.to_string_lossy());
        for (key, port) in &self.ports {
            out = out.replace(&format!("{{port:{key}}}"), &port.to_string());
        }
        out
    }
}

/// A service that is one process with templated arguments.
pub struct Simple {
    pub exe: &'static str,
    pub args: &'static [&'static str],
    /// Working directory template; empty = the install dir.
    pub cwd: &'static str,
    /// Files glint rewrites before every start: (file name in `{conf}`, contents).
    pub conf: Option<fn(&Ctx) -> Vec<(&'static str, String)>>,
    /// The user's own include in `{conf}`, created once: (file name, first contents).
    pub custom: Option<(&'static str, &'static str)>,
    /// Runs once when `{data}` is empty (PostgreSQL `initdb`).
    pub init: Option<(&'static str, &'static [&'static str])>,
    pub stop: Stop,
    /// Ports the service must be able to bind.
    pub ports: &'static [&'static str],
    /// `{data}` is per version (database files are not portable across versions).
    pub data_per_version: bool,
    /// A button that opens a URL while the service runs: (label, URL template).
    pub open: Option<(&'static str, &'static str)>,
    /// Offered (never applied on its own) for the active php.ini: (key, value template).
    pub php_ini: &'static [(&'static str, &'static str)],
}

/// MySQL-compatible servers; `mysql.rs` runs both through this.
pub struct Sql {
    pub server: &'static str,
    pub client: &'static str,
    pub admin: &'static str,
    /// Creates the data directory: (exe, args). `{ini}` and `{data}` are filled in.
    pub init: (&'static str, &'static [&'static str]),
    /// `<ini_stem>-<ver>.ini` next to the data dir.
    pub ini_stem: &'static str,
    /// Lines only this flavor understands.
    pub ini_extra: &'static str,
    /// Client flags for "root has no password yet".
    pub client_nopw: &'static [&'static str],
    /// Server args that validate the ini without starting.
    pub check: &'static [&'static str],
    pub port: &'static str,
}

pub enum Run {
    /// A tool: nothing to start.
    None,
    /// php-cgi pools, started for the PHP versions the sites use.
    PhpPool,
    Apache,
    Nginx,
    /// One FrankenPHP (Caddy + embedded PHP) process for every FrankenPHP site.
    Frankenphp,
    Sql(&'static Sql),
    Simple(&'static Simple),
}

pub struct Engine {
    pub kind: Kind,
    pub slug: &'static str,
    pub label: &'static str,
    pub hint: &'static str,
    pub group: Group,
    /// `apps\<slug>-<ver>` when true, else one unversioned `apps\<slug>`.
    pub versioned: bool,
    /// Several versions may be installed side by side with one of them active.
    pub multi: bool,
    /// How many version parts make a series in the picker (Node: 1, most: 2).
    pub series_parts: usize,
    /// Name a non-archive download gets inside the install dir.
    pub single: &'static str,
    /// The main executable, like `Shim::path`.
    pub exe: &'static str,
    /// Local archive names: (lowercase prefix before the version, extension).
    pub files: &'static [(&'static str, &'static str)],
    pub shims: &'static [Shim],
    pub ports: &'static [Port],
    pub run: Run,
    pub sources: &'static [Source],
    /// Runs after extraction (php.ini, composer.bat).
    pub post: Option<fn(&Path) -> Result<(), String>>,
    /// Shown in the catalogue row when the engine cannot be run as a service yet.
    pub note: &'static str,
    /// Environment variables that point into the active install dir: (name, path inside
    /// it, empty = the dir itself, `{root}/x` = shared under the env root, `=x` = the value x).
    /// Shims and the glint Terminal set them.
    pub env: &'static [(&'static str, &'static str)],
}

impl Engine {
    pub fn source_for(&self, os: &str, arch: &str) -> Option<&'static Source> {
        self.sources.iter().find(|s| s.os == os && (s.arch == arch || s.arch == "any"))
    }

    /// The build for the machine glint runs on; `None` shows "Not available on this OS yet".
    pub fn source(&self) -> Option<&'static Source> {
        self.source_for(std::env::consts::OS, std::env::consts::ARCH)
    }

    /// The key of the "joins the stack" setting; PHP pools follow the sites instead.
    pub fn toggle(&self) -> Option<&'static str> {
        match self.run {
            Run::None | Run::PhpPool => None,
            _ => Some(self.slug),
        }
    }

    pub fn series(&self, version: &str) -> String {
        version.split('.').take(self.series_parts).collect::<Vec<_>>().join(".")
    }
}

/// `bin/mysql` -> `<dir>\bin\mysql.exe` on Windows; a written extension is kept.
pub fn resolve(dir: &Path, rel: &str) -> PathBuf {
    resolve_for(dir, rel, cfg!(windows))
}

pub fn resolve_for(dir: &Path, rel: &str, windows: bool) -> PathBuf {
    let mut path = dir.to_path_buf();
    let mut parts = rel.split('/').peekable();
    while let Some(part) = parts.next() {
        if parts.peek().is_none() && !part.contains('.') && windows {
            path.push(format!("{part}.exe"));
        } else {
            path.push(part);
        }
    }
    path
}

pub fn get(kind: Kind) -> &'static Engine {
    ENGINES.iter().find(|e| e.kind == kind).expect("every Kind has an engine row")
}

pub fn sql(kind: Kind) -> Option<&'static Sql> {
    match get(kind).run {
        Run::Sql(sql) => Some(sql),
        _ => None,
    }
}

pub fn simple(kind: Kind) -> Option<&'static Simple> {
    match get(kind).run {
        Run::Simple(simple) => Some(simple),
        _ => None,
    }
}

/// Every configurable port, in table order.
pub fn ports() -> impl Iterator<Item = (&'static Engine, &'static Port)> {
    ENGINES.iter().flat_map(|e| e.ports.iter().map(move |p| (e, p)))
}

pub fn port_default(key: &str) -> u16 {
    ports().find(|(_, p)| p.key == key).map_or(0, |(_, p)| p.default)
}

pub const PHP_BASE: &str = "php_port_base";

/// Apache's default ports. Windows lets anyone listen on 80/443, so sites open as
/// http://site.test, as on Laragon; elsewhere ports below 1024 need root.
#[cfg(windows)]
pub const APACHE_PORTS: (u16, u16) = (80, 443);
#[cfg(not(windows))]
pub const APACHE_PORTS: (u16, u16) = (8080, 8443);

/// Every port is 1-65535, distinct, and outside the four-port FastCGI pool of each PHP version.
/// `named` holds (label, port) of all ports except the FastCGI base.
pub fn validate_ports(named: &[(String, u16)], base: u16, php: &[String]) -> Result<(), String> {
    for (i, (name, port)) in named.iter().enumerate() {
        if *port == 0 {
            return Err(format!("{name} port must be 1-65535"));
        }
        if let Some((other, _)) = named[..i].iter().find(|(_, p)| p == port) {
            return Err(format!("{name} and {other} both use port {port}"));
        }
    }
    for ver in php {
        let mut parts = ver.split('.');
        let major: u32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        let minor: u32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        let first = u32::from(base) + (major * 10 + minor) * 10;
        if first + 3 > 65535 {
            return Err(format!("PHP {ver} pool would pass port 65535; lower the FastCGI base"));
        }
        if let Some((name, port)) = named.iter().find(|(_, p)| (first..=first + 3).contains(&u32::from(*p))) {
            return Err(format!("{name} port {port} collides with the PHP {ver} pool ({first}-{})", first + 3));
        }
    }
    Ok(())
}

const fn pin(version: &'static str, url: &'static str, sha256: Option<&'static str>) -> Pin {
    Pin { version, url, sha256 }
}

const fn src(os: &'static str, arch: &'static str, index: Index, url: &'static str, pins: &'static [Pin]) -> Source {
    Source { os, arch, trust: Trust::Official, index, url, mirrors: &[], pins, parts: &[], note: "", tagger: None }
}

const fn shim(name: &'static str, path: &'static str) -> Shim {
    Shim { name, path, via: None, args: &[] }
}

const fn port(key: &'static str, label: &'static str, default: u16) -> Port {
    Port { key, label, default }
}

/// A row with the common defaults; the table overrides what differs.
const fn tool(kind: Kind, slug: &'static str, label: &'static str, hint: &'static str, group: Group) -> Engine {
    Engine {
        kind,
        slug,
        label,
        hint,
        group,
        versioned: true,
        multi: true,
        series_parts: 2,
        single: "",
        exe: "",
        files: &[],
        shims: &[],
        ports: &[],
        run: Run::None,
        sources: &[],
        post: None,
        note: "",
        env: &[],
    }
}

fn nginx_branch(version: &str) -> Option<&'static str> {
    let minor: u32 = version.split('.').nth(1)?.parse().ok()?;
    Some(if minor % 2 == 0 { "stable" } else { "mainline" })
}

/// The PHP inside each Windows FrankenPHP zip (its `snapshot.txt`), shown in the picker.
/// Linux/macOS builds embed their own PHP; glint reads it from `frankenphp version` once installed.
fn frankenphp_windows_php(version: &str) -> Option<&'static str> {
    Some(match version {
        "1.14.0" => "PHP 8.6.0",
        "1.13.6" => "PHP 8.5.13",
        "1.13.1" | "1.13.2" | "1.13.3" | "1.13.4" | "1.13.5" => "PHP 8.5.12",
        "1.12.7" | "1.13.0" => "PHP 8.5.11",
        "1.12.6" => "PHP 8.5.9",
        "1.12.4" | "1.12.5" => "PHP 8.5.8",
        "1.12.3" => "PHP 8.5.7",
        "1.12.2" => "PHP 8.5.6",
        "1.12.1" => "PHP 8.5.5",
        "1.12.0" => "PHP 8.5.3",
        _ => return None,
    })
}

fn composer_bat(dest: &Path) -> Result<(), String> {
    if cfg!(windows) {
        std::fs::write(dest.join("composer.bat"), "@php \"%~dp0composer.phar\" %*\r\n")
            .map_err(|e| format!("Could not write composer.bat: {e}"))?;
    }
    Ok(())
}

/// The Unix Hurl archive keeps the binary in `bin/`; the table's exe is `hurl` at the top.
fn hurl_layout(dest: &Path) -> Result<(), String> {
    let top = resolve(dest, "hurl");
    let nested = resolve(dest, "bin/hurl");
    if !top.is_file() && nested.is_file() {
        // Relative, so the link survives moving the data folder.
        let target = if cfg!(unix) { Path::new("bin").join("hurl") } else { nested };
        super::platform::link(&target, &top)?;
    }
    Ok(())
}

/// DBX on Linux arrives as an AppImage: unpacked once (`--appimage-extract`, so no FUSE is
/// needed) behind a `DBX` launcher. On macOS the `.app.tar.gz` gives `DBX.app`; the launcher
/// runs the bundle's executable. Windows' portable zip already has `DBX.exe`.
fn dbx_layout(dest: &Path) -> Result<(), String> {
    use std::fs;
    let launcher = resolve(dest, "DBX");
    if launcher.is_file() {
        return Ok(());
    }
    let entries: Vec<PathBuf> = fs::read_dir(dest).map_err(|e| format!("Could not read {}: {e}", dest.display()))?.flatten().map(|e| e.path()).collect();
    let target = if let Some(image) = entries.iter().find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("appimage"))) {
        super::platform::make_executable(image);
        let out = std::process::Command::new(image)
            .arg("--appimage-extract")
            .current_dir(dest)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .output()
            .map_err(|e| format!("Could not run {} --appimage-extract: {e}", image.display()))?;
        if !out.status.success() || !dest.join("squashfs-root").join("AppRun").exists() {
            return Err(format!("Could not unpack the DBX AppImage: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
        let _ = fs::remove_file(image);
        String::from("squashfs-root/AppRun")
    } else if let Some(app) = entries.iter().find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("app"))) {
        let plist = fs::read_to_string(app.join("Contents").join("Info.plist")).unwrap_or_default();
        let name = bundle_executable(&plist)
            .or_else(|| fs::read_dir(app.join("Contents").join("MacOS")).ok()?.flatten().next().map(|e| e.file_name().to_string_lossy().into_owned()))
            .ok_or_else(|| format!("{} has no executable", app.display()))?;
        format!("{}/Contents/MacOS/{name}", app.file_name().unwrap_or_default().to_string_lossy())
    } else {
        return Err(format!("{} holds no DBX program", dest.display()));
    };
    fs::write(&launcher, dbx_launcher(&target)).map_err(|e| format!("Could not write {}: {e}", launcher.display()))?;
    super::platform::make_executable(&launcher);
    Ok(())
}

/// `exec`, so the pid glint sees is DBX itself.
fn dbx_launcher(target: &str) -> String {
    format!("#!/bin/sh\nexec \"$(dirname \"$0\")/{target}\" \"$@\"\n")
}

/// `CFBundleExecutable` from an `Info.plist` (XML form).
fn bundle_executable(plist: &str) -> Option<String> {
    let after = &plist[plist.find("<key>CFBundleExecutable</key>")? + "<key>CFBundleExecutable</key>".len()..];
    let start = after.find("<string>")? + "<string>".len();
    let end = after[start..].find("</string>")?;
    Some(after[start..start + end].trim().to_string()).filter(|s| !s.is_empty())
}

/// Linux MySQL tarballs need libaio/libnuma; links `libaio.so.1t64` when that is all there
/// is. A missing library is reported again (as an error) by Set up.
fn sql_layout(dest: &Path) -> Result<(), String> {
    let _ = super::platform::check_sql_libs(&resolve(dest, "bin/mysqld"));
    Ok(())
}

/// `sdkmanager` only accepts an SDK root shaped `<root>\cmdline-tools\latest\bin`; the zip
/// unpacks to `bin` and `lib` directly.
fn android_layout(dest: &Path) -> Result<(), String> {
    let latest = dest.join("cmdline-tools").join("latest");
    if latest.is_dir() {
        return Ok(());
    }
    std::fs::create_dir_all(&latest).map_err(|e| format!("Could not create {}: {e}", latest.display()))?;
    let entries = std::fs::read_dir(dest).map_err(|e| format!("Could not read {}: {e}", dest.display()))?;
    for entry in entries.flatten() {
        if entry.file_name() == "cmdline-tools" {
            continue;
        }
        let to = latest.join(entry.file_name());
        std::fs::rename(entry.path(), &to).map_err(|e| format!("Could not move {}: {e}", entry.path().display()))?;
    }
    Ok(())
}

/// The macOS Temurin archive is an app bundle (`Contents/Home/bin/java`); the table's paths
/// start at the JDK home, so its contents move up.
fn jdk_layout(dest: &Path) -> Result<(), String> {
    let home = dest.join("Contents").join("Home");
    if !home.is_dir() {
        return Ok(());
    }
    let entries = std::fs::read_dir(&home).map_err(|e| format!("Could not read {}: {e}", home.display()))?;
    for entry in entries.flatten() {
        let to = dest.join(entry.file_name());
        std::fs::rename(entry.path(), &to).map_err(|e| format!("Could not move {}: {e}", entry.path().display()))?;
    }
    let _ = std::fs::remove_dir_all(dest.join("Contents"));
    Ok(())
}

/// msys2 Redis reads `C:/...` as a relative path, so everything is relative to `{conf}`,
/// which is also the working directory. `include` comes first: `dir` changes the working
/// directory, and glint's bind and port must win over the custom file. The log file is named
/// because this build does not write to the redirected stdout.
fn redis_conf(ctx: &Ctx) -> Vec<(&'static str, String)> {
    vec![(
        "redis.conf",
        format!(
            "# Generated by glint; put your settings in custom.conf.\ninclude custom.conf\nbind 127.0.0.1\nport {}\nprotected-mode yes\nlogfile ../../logs/redis.log\ndir ../../data/redis\n",
            ctx.port("redis_port")
        ),
    )]
}

static MYSQL: Sql = Sql {
    server: "bin/mysqld",
    client: "bin/mysql",
    admin: "bin/mysqladmin",
    init: ("bin/mysqld", &["--defaults-file={ini}", "--initialize-insecure", "--console"]),
    ini_stem: "my",
    ini_extra: "mysqlx=OFF\n",
    client_nopw: &["--skip-password"],
    check: &["--validate-config"],
    port: "mysql_port",
};

static MARIADB: Sql = Sql {
    server: "bin/mariadbd",
    client: "bin/mariadb",
    admin: "bin/mariadb-admin",
    init: ("bin/mariadb-install-db", &["--datadir={data}"]),
    ini_stem: "mariadb",
    ini_extra: "",
    client_nopw: &[],
    check: &["--help", "--verbose"],
    port: "mariadb_port",
};

static REDIS: Simple = Simple {
    exe: "redis-server",
    args: &["redis.conf"],
    cwd: "{conf}",
    conf: Some(redis_conf),
    custom: Some(("custom.conf", "# Your Redis settings; glint never rewrites this file.\n")),
    init: None,
    stop: Stop::Cmd { exe: "redis-cli", args: &["-h", "127.0.0.1", "-p", "{port:redis_port}", "shutdown"] },
    ports: &["redis_port"],
    data_per_version: false,
    open: None,
    php_ini: &[],
};

static MEMCACHED: Simple = Simple {
    exe: "bin/memcached",
    args: &["-l", "127.0.0.1", "-p", "{port:memcached_port}", "-U", "0"],
    cwd: "",
    conf: None,
    custom: None,
    init: None,
    stop: Stop::Kill,
    ports: &["memcached_port"],
    data_per_version: false,
    open: None,
    php_ini: &[],
};

static MAILPIT: Simple = Simple {
    exe: "mailpit",
    args: &["--smtp", "127.0.0.1:{port:mailpit_smtp}", "--listen", "127.0.0.1:{port:mailpit_ui}", "--database", "{data}/mailpit.db"],
    cwd: "",
    conf: None,
    custom: None,
    init: None,
    stop: Stop::Kill,
    ports: &["mailpit_smtp", "mailpit_ui"],
    data_per_version: false,
    open: Some(("Open inbox", "http://127.0.0.1:{port:mailpit_ui}/")),
    php_ini: &[("SMTP", "127.0.0.1"), ("smtp_port", "{port:mailpit_smtp}"), ("sendmail_from", "glint@localhost.test")],
};

static POSTGRES: Simple = Simple {
    exe: "bin/postgres",
    args: &["-D", "{data}", "-p", "{port:postgres_port}", "-h", "127.0.0.1"],
    cwd: "",
    conf: None,
    custom: None,
    init: Some(("bin/initdb", &["-D", "{data}", "-U", "postgres", "-E", "UTF8", "--locale=C", "--auth=trust"])),
    stop: Stop::Cmd { exe: "bin/pg_ctl", args: &["stop", "-D", "{data}", "-m", "fast"] },
    ports: &["postgres_port"],
    data_per_version: true,
    open: None,
    php_ini: &[],
};

const GH: &str = "https://github.com";

// Per-OS pieces of the table. Kept out of `ENGINES`: control flow in a static initializer
// stops the promotion its `&[pin(...)]` arguments rely on.
#[cfg(windows)]
const PHP_SHIMS: &[Shim] = &[shim("php", "php"), shim("php-cgi", "php-cgi")];
#[cfg(not(windows))]
const PHP_SHIMS: &[Shim] = &[shim("php", "php"), shim("php-fpm", "php-fpm")];
#[cfg(windows)]
const PHP_ENV: &[(&str, &str)] = &[];
#[cfg(not(windows))]
const PHP_ENV: &[(&str, &str)] = &[("PHPRC", "")];
const PHP_HINT: &str = if cfg!(windows) { "CLI, php-cgi and php.ini per version" } else { "CLI, php-fpm and php.ini per version" };
#[cfg(windows)]
const FRANKENPHP_SHIMS: &[Shim] = &[shim("frankenphp", "frankenphp"), shim("frankenphp-php", "php")];
// The static Unix binary has no php CLI; `bin/php` (written on install) runs `frankenphp php-cli`.
#[cfg(not(windows))]
const FRANKENPHP_SHIMS: &[Shim] = &[shim("frankenphp", "frankenphp"), shim("frankenphp-php", "bin/php")];
const MKCERT_FILE: &str = if cfg!(windows) { "mkcert.exe" } else { "mkcert" };
const CLOUDFLARED_FILE: &str = if cfg!(windows) { "cloudflared.exe" } else { "cloudflared" };
#[cfg(windows)]
const PYTHON_EXE: &str = "tools/python";
// python-build-standalone keeps the usual Unix layout.
#[cfg(not(windows))]
const PYTHON_EXE: &str = "bin/python3";
#[cfg(windows)]
const PYTHON_SHIMS: &[Shim] = &[shim("python", "tools/python"), shim("pip", "tools/Scripts/pip")];
#[cfg(not(windows))]
const PYTHON_SHIMS: &[Shim] = &[shim("python", "bin/python3"), shim("pip", "bin/pip3")];
#[cfg(windows)]
const FLUTTER_EXE: &str = "bin/flutter.bat";
#[cfg(not(windows))]
const FLUTTER_EXE: &str = "bin/flutter";
#[cfg(windows)]
const FLUTTER_SHIMS: &[Shim] = &[shim("flutter", "bin/flutter.bat"), shim("dart", "bin/dart.bat")];
#[cfg(not(windows))]
const FLUTTER_SHIMS: &[Shim] = &[shim("flutter", "bin/flutter"), shim("dart", "bin/dart")];
#[cfg(windows)]
const ANDROID_EXE: &str = "cmdline-tools/latest/bin/sdkmanager.bat";
#[cfg(not(windows))]
const ANDROID_EXE: &str = "cmdline-tools/latest/bin/sdkmanager";
#[cfg(windows)]
const ANDROID_SHIMS: &[Shim] = &[shim("sdkmanager", "cmdline-tools/latest/bin/sdkmanager.bat"), shim("avdmanager", "cmdline-tools/latest/bin/avdmanager.bat")];
#[cfg(not(windows))]
const ANDROID_SHIMS: &[Shim] = &[shim("sdkmanager", "cmdline-tools/latest/bin/sdkmanager"), shim("avdmanager", "cmdline-tools/latest/bin/avdmanager")];
/// Engines with no portable Linux or macOS build: glint links the installed program and runs
/// it as the user with its own config (`catalog::pinned` reads its version).
const SYSTEM_NOTE: &str = "uses the one installed on this system (apt/dnf/pacman/zypper/brew); glint runs its own instance";
const PG_NOTE: &str = "community build (theseus-rs/postgresql-binaries): PostgreSQL publishes no portable build for this OS; user postgres, trust auth on 127.0.0.1 (no password)";
const PG_INDEX: Index = Index::Github { repo: "theseus-rs/postgresql-binaries", tag: "{v}" };
const PYTHON_NOTE: &str = "python-build-standalone (the builds uv installs): full Python with pip and venv";
const MONGO_INDEX: &str = "https://downloads.mongodb.org/current.json";
const MONGO_LINUX_NOTE: &str = "server only, built for Ubuntu 22.04: needs OpenSSL 3 and libcurl 4; mongosh is a separate download";
const MONGO_MAC_NOTE: &str = "server only; mongosh is a separate download";
const FLUTTER_UNIX_NOTE: &str = "stable channel only; about 2 GB per version; needs git, curl and unzip on PATH";
/// Every stable Dart SDK release, from the listing of its archive bucket.
const DART_INDEX: Index = Index::Scan {
    url: "https://storage.googleapis.com/storage/v1/b/dart-archive/o?prefix=channels/stable/release/&delimiter=/",
    prefix: "\"channels/stable/release/",
    suffix: "/\"",
    must: ".",
};

pub static ENGINES: &[Engine] = &[
    Engine {
        versioned: true,
        exe: "php",
        files: &[("php-", ".zip")],
        // Windows pools php-cgi; Linux/macOS run one php-fpm per version.
        shims: PHP_SHIMS,
        // The static Unix CLI has a compiled-in ini path; PHPRC points it at the version's php.ini.
        env: PHP_ENV,
        ports: &[port(PHP_BASE, "PHP FastCGI base", 9100)],
        run: Run::PhpPool,
        post: Some(super::phpini::prepare),
        sources: &[
            src(
                "windows",
                "x86_64",
                Index::PhpWindows,
                "",
                &[
                    pin(
                        "8.3.37",
                        "https://windows.php.net/downloads/releases/archives/php-8.3.37-nts-Win32-vs16-x64.zip",
                        Some("38808a798485e1c0938dfcce7e942131415fc6c7834f83a5a85a4c4edb5539d6"),
                    ),
                    pin(
                        "7.4.33",
                        "https://windows.php.net/downloads/releases/archives/php-7.4.33-nts-Win32-vc15-x64.zip",
                        Some("14ae3250d4447c8ccfc4c45a70d90adfbcd61e728d85f0be56a7ddf8f9c8aace"),
                    ),
                ],
            ),
            // static-php-cli "bulk": php-fpm here, the CLI is the second part.
            Source {
                parts: &["https://dl.static-php.dev/static-php-cli/bulk/php-{v}-cli-linux-x86_64.tar.gz"],
                note: "static build: php-fpm + cli, extensions built in, no 7.4",
                ..src(
                    "linux",
                    "x86_64",
                    Index::Scan { url: "https://dl.static-php.dev/static-php-cli/bulk/?format=json", prefix: "php-", suffix: "-fpm-linux-x86_64.tar.gz", must: "" },
                    "https://dl.static-php.dev/static-php-cli/bulk/php-{v}-fpm-linux-x86_64.tar.gz",
                    &[pin("8.4.23", "https://dl.static-php.dev/static-php-cli/bulk/php-8.4.23-fpm-linux-x86_64.tar.gz", Some("40e341db82e5e90450122462aa6038fe653b63da951c1da1f10b15d0da4a26a0"))],
                )
            },
            Source {
                parts: &["https://dl.static-php.dev/static-php-cli/bulk/php-{v}-cli-linux-aarch64.tar.gz"],
                note: "static build: php-fpm + cli, extensions built in, no 7.4",
                ..src(
                    "linux",
                    "aarch64",
                    Index::Scan { url: "https://dl.static-php.dev/static-php-cli/bulk/?format=json", prefix: "php-", suffix: "-fpm-linux-aarch64.tar.gz", must: "" },
                    "https://dl.static-php.dev/static-php-cli/bulk/php-{v}-fpm-linux-aarch64.tar.gz",
                    &[pin("8.4.23", "https://dl.static-php.dev/static-php-cli/bulk/php-8.4.23-fpm-linux-aarch64.tar.gz", None)],
                )
            },
            Source {
                parts: &["https://dl.static-php.dev/static-php-cli/bulk/php-{v}-cli-macos-aarch64.tar.gz"],
                note: "static build: php-fpm + cli, extensions built in, no 7.4",
                ..src(
                    "macos",
                    "aarch64",
                    Index::Scan { url: "https://dl.static-php.dev/static-php-cli/bulk/?format=json", prefix: "php-", suffix: "-fpm-macos-aarch64.tar.gz", must: "" },
                    "https://dl.static-php.dev/static-php-cli/bulk/php-{v}-fpm-macos-aarch64.tar.gz",
                    &[pin("8.4.23", "https://dl.static-php.dev/static-php-cli/bulk/php-8.4.23-fpm-macos-aarch64.tar.gz", None)],
                )
            },
            Source {
                parts: &["https://dl.static-php.dev/static-php-cli/bulk/php-{v}-cli-macos-x86_64.tar.gz"],
                note: "static build: php-fpm + cli, extensions built in, no 7.4",
                ..src(
                    "macos",
                    "x86_64",
                    Index::Scan { url: "https://dl.static-php.dev/static-php-cli/bulk/?format=json", prefix: "php-", suffix: "-fpm-macos-x86_64.tar.gz", must: "" },
                    "https://dl.static-php.dev/static-php-cli/bulk/php-{v}-fpm-macos-x86_64.tar.gz",
                    &[pin("8.4.23", "https://dl.static-php.dev/static-php-cli/bulk/php-8.4.23-fpm-macos-x86_64.tar.gz", None)],
                )
            },
        ],
        ..tool(Kind::Php, "php", "PHP", PHP_HINT, Group::Php)
    },
    Engine {
        exe: "bin/httpd",
        files: &[("httpd-", ".zip")],
        shims: &[shim("httpd", "bin/httpd")],
        ports: &[port("apache_http", "Apache HTTP", APACHE_PORTS.0), port("apache_https", "Apache HTTPS", APACHE_PORTS.1)],
        run: Run::Apache,
        sources: &[
            Source {
                trust: Trust::Community,
                note: "Apache Lounge build (the Apache project ships source only)",
                ..src(
                    "windows",
                    "x86_64",
                    Index::None,
                    "",
                    &[pin(
                        "2.4.71",
                        "https://www.apachelounge.com/download/VS18/binaries/httpd-2.4.71-261112-Win64-VS18.zip",
                        Some("44961a929dff16b767b3adbcea55760a942a00239b2891dc55806be34029e1fc"),
                    )],
                )
            },
            // No portable httpd exists for Linux/macOS: glint links the installed one and runs
            // it as the user with its own config (`catalog::pinned` reads its version).
            Source {
                note: "uses the Apache httpd installed on this system (apt/dnf/pacman/zypper/brew); glint runs its own instance",
                ..src("linux", "any", Index::None, "", &[pin("2.4", "system:apache", None)])
            },
            Source {
                note: "uses the Apache httpd of macOS or Homebrew; glint runs its own instance",
                ..src("macos", "any", Index::None, "", &[pin("2.4", "system:apache", None)])
            },
        ],
        ..tool(Kind::Apache, "apache", "Apache", "Local web server; honours .htaccess", Group::Web)
    },
    Engine {
        exe: "bin/mysql",
        files: &[("mysql-", ".zip")],
        shims: &[shim("mysql", "bin/mysql"), shim("mysqldump", "bin/mysqldump"), shim("mysqladmin", "bin/mysqladmin")],
        ports: &[port("mysql_port", "MySQL", 3306)],
        run: Run::Sql(&MYSQL),
        post: Some(sql_layout),
        sources: &[
            Source {
                mirrors: &["https://cdn.mysql.com/archives/mysql-{mm}/mysql-{v}-winx64.zip"],
                ..src(
                    "windows",
                    "x86_64",
                    Index::None,
                    "https://cdn.mysql.com/Downloads/MySQL-{mm}/mysql-{v}-winx64.zip",
                    &[
                        pin("8.4.13.1", "https://cdn.mysql.com/Downloads/MySQL-8.4/mysql-8.4.13.1-winx64.zip", None),
                        pin("8.4.3", "https://cdn.mysql.com/archives/mysql-8.4/mysql-8.4.3-winx64.zip", None),
                    ],
                )
            },
            Source {
                note: "needs libaio.so.1 and libnuma.so.1 from the system",
                ..src(
                    "linux",
                    "x86_64",
                    Index::None,
                    "https://cdn.mysql.com/Downloads/MySQL-{mm}/mysql-{v}-linux-glibc2.28-x86_64-minimal.tar.xz",
                    &[pin(
                        "8.4.13.1",
                        "https://cdn.mysql.com/Downloads/MySQL-8.4/mysql-8.4.13.1-linux-glibc2.28-x86_64-minimal.tar.xz",
                        Some("88a70ec3dd9b55a79c0767b352022de95ff9b6ba7db439b6a7577544b4dce160"),
                    )],
                )
            },
            Source {
                note: "824 MB download (no minimal build); needs libaio.so.1 and libnuma.so.1",
                ..src(
                    "linux",
                    "aarch64",
                    Index::None,
                    "https://cdn.mysql.com/Downloads/MySQL-{mm}/mysql-{v}-linux-glibc2.28-aarch64.tar.xz",
                    &[pin("8.4.13.1", "https://cdn.mysql.com/Downloads/MySQL-8.4/mysql-8.4.13.1-linux-glibc2.28-aarch64.tar.xz", None)],
                )
            },
            src(
                "macos",
                "aarch64",
                Index::None,
                "https://cdn.mysql.com/Downloads/MySQL-{mm}/mysql-{v}-macos15-arm64.tar.gz",
                &[pin("8.4.13.1", "https://cdn.mysql.com/Downloads/MySQL-8.4/mysql-8.4.13.1-macos15-arm64.tar.gz", None)],
            ),
            Source {
                note: "Intel Mac builds stop at 8.4.11",
                ..src(
                    "macos",
                    "x86_64",
                    Index::None,
                    "",
                    &[pin("8.4.11", "https://cdn.mysql.com/archives/mysql-8.4/mysql-8.4.11-macos15-x86_64.tar.gz", None)],
                )
            },
        ],
        ..tool(Kind::Mysql, "mysql", "MySQL", "One data directory per version", Group::Database)
    },
    Engine {
        versioned: false,
        multi: false,
        single: "composer.phar",
        exe: "composer.phar",
        files: &[],
        shims: &[Shim { name: "composer", path: "composer.phar", via: Some(Kind::Php), args: &[] }],
        post: Some(composer_bat),
        sources: &[Source {
            arch: "any",
            ..src("windows", "any", Index::None, "", &[pin("2.10", "https://getcomposer.org/download/latest-stable/composer.phar", None)])
        },
        src("linux", "any", Index::None, "", &[pin("2.10", "https://getcomposer.org/download/latest-stable/composer.phar", None)]),
        src("macos", "any", Index::None, "", &[pin("2.10", "https://getcomposer.org/download/latest-stable/composer.phar", None)])],
        ..tool(Kind::Composer, "composer", "Composer", "Dependency manager (latest stable)", Group::Tool)
    },
    Engine {
        versioned: false,
        multi: false,
        single: MKCERT_FILE,
        exe: "mkcert",
        files: &[("mkcert-v", ".exe")],
        shims: &[shim("mkcert", "mkcert")],
        sources: &[
            src("windows", "x86_64", Index::None, "", &[pin("1.4.4", "https://github.com/FiloSottile/mkcert/releases/download/v1.4.4/mkcert-v1.4.4-windows-amd64.exe", None)]),
            src("linux", "x86_64", Index::None, "", &[pin("1.4.4", "https://github.com/FiloSottile/mkcert/releases/download/v1.4.4/mkcert-v1.4.4-linux-amd64", None)]),
            src("linux", "aarch64", Index::None, "", &[pin("1.4.4", "https://github.com/FiloSottile/mkcert/releases/download/v1.4.4/mkcert-v1.4.4-linux-arm64", None)]),
            src("macos", "x86_64", Index::None, "", &[pin("1.4.4", "https://github.com/FiloSottile/mkcert/releases/download/v1.4.4/mkcert-v1.4.4-darwin-amd64", None)]),
            src("macos", "aarch64", Index::None, "", &[pin("1.4.4", "https://github.com/FiloSottile/mkcert/releases/download/v1.4.4/mkcert-v1.4.4-darwin-arm64", None)]),
        ],
        ..tool(Kind::Mkcert, "mkcert", "mkcert", "Local HTTPS certificates", Group::Tool)
    },
    Engine {
        exe: "DBX",
        post: Some(dbx_layout),
        files: &[("dbx_", ".zip")],
        sources: &[
            src(
                "windows",
                "x86_64",
                Index::Github { repo: "t8y2/dbx", tag: "v{v}" },
                "https://github.com/t8y2/dbx/releases/download/v{v}/DBX_{v}_x64-portable.zip",
                &[pin(
                    "0.6.76",
                    "https://github.com/t8y2/dbx/releases/download/v0.6.76/DBX_0.6.76_x64-portable.zip",
                    Some("3fd422171173c598a34779bdd85f64d1ce1b2bbbc93a37feb1a86477189bf354"),
                )],
            ),
            Source {
                note: "AppImage, extracted on install",
                ..src(
                    "linux",
                    "x86_64",
                    Index::Github { repo: "t8y2/dbx", tag: "v{v}" },
                    "https://github.com/t8y2/dbx/releases/download/v{v}/DBX_{v}_amd64.AppImage",
                    &[pin("0.6.76", "https://github.com/t8y2/dbx/releases/download/v0.6.76/DBX_0.6.76_amd64.AppImage", None)],
                )
            },
            Source {
                note: "AppImage, extracted on install",
                ..src(
                    "linux",
                    "aarch64",
                    Index::Github { repo: "t8y2/dbx", tag: "v{v}" },
                    "https://github.com/t8y2/dbx/releases/download/v{v}/DBX_{v}_arm64.AppImage",
                    &[pin("0.6.76", "https://github.com/t8y2/dbx/releases/download/v0.6.76/DBX_0.6.76_arm64.AppImage", None)],
                )
            },
            Source {
                note: "asset names vary per release; read them from latest.json",
                ..src("macos", "x86_64", Index::None, "", &[pin("0.6.76", "https://github.com/t8y2/dbx/releases/download/v0.6.76/DBX_x64.app.tar.gz", None)])
            },
            Source {
                note: "asset names vary per release; read them from latest.json",
                ..src(
                    "macos",
                    "aarch64",
                    Index::None,
                    "",
                    &[pin("0.6.76", "https://github.com/t8y2/dbx/releases/download/v0.6.76/DBX_0.6.76-beta.20261128.1_arm64.app.tar.gz", None)],
                )
            },
        ],
        ..tool(Kind::Dbx, "dbx", "DBX", "Database client opened by the Database page", Group::Tool)
    },
    Engine {
        exe: "hurl",
        files: &[("hurl-", ".zip")],
        post: Some(hurl_layout),
        shims: &[shim("hurl", "hurl")],
        sources: &[
            src(
                "windows",
                "x86_64",
                Index::Github { repo: "Orange-OpenSource/hurl", tag: "{v}" },
                "https://github.com/Orange-OpenSource/hurl/releases/download/{v}/hurl-{v}-x86_64-pc-windows-msvc.zip",
                &[pin(
                    "8.1.0",
                    "https://github.com/Orange-OpenSource/hurl/releases/download/8.1.0/hurl-8.1.0-x86_64-pc-windows-msvc.zip",
                    Some("dd4eb70d966f37f872d5df9be3926ea18d97e9a93f216cd0875bf0db447d7798"),
                )],
            ),
            Source {
                note: "needs libxml2.so.2 and libcurl.so.4 from the system",
                ..src(
                    "linux",
                    "x86_64",
                    Index::Github { repo: "Orange-OpenSource/hurl", tag: "{v}" },
                    "https://github.com/Orange-OpenSource/hurl/releases/download/{v}/hurl-{v}-x86_64-unknown-linux-gnu.tar.gz",
                    &[pin(
                        "8.1.0",
                        "https://github.com/Orange-OpenSource/hurl/releases/download/8.1.0/hurl-8.1.0-x86_64-unknown-linux-gnu.tar.gz",
                        Some("b497e7ab328100c507f1f3323ebe7cc5990d831ae4f9473b74d40b02971da4ca"),
                    )],
                )
            },
            Source {
                note: "needs libxml2.so.2 and libcurl.so.4 from the system",
                ..src(
                    "linux",
                    "aarch64",
                    Index::Github { repo: "Orange-OpenSource/hurl", tag: "{v}" },
                    "https://github.com/Orange-OpenSource/hurl/releases/download/{v}/hurl-{v}-aarch64-unknown-linux-gnu.tar.gz",
                    &[pin("8.1.0", "https://github.com/Orange-OpenSource/hurl/releases/download/8.1.0/hurl-8.1.0-aarch64-unknown-linux-gnu.tar.gz", None)],
                )
            },
            src(
                "macos",
                "aarch64",
                Index::Github { repo: "Orange-OpenSource/hurl", tag: "{v}" },
                "https://github.com/Orange-OpenSource/hurl/releases/download/{v}/hurl-{v}-aarch64-apple-darwin.tar.gz",
                &[pin("8.1.0", "https://github.com/Orange-OpenSource/hurl/releases/download/8.1.0/hurl-8.1.0-aarch64-apple-darwin.tar.gz", None)],
            ),
            src(
                "macos",
                "x86_64",
                Index::Github { repo: "Orange-OpenSource/hurl", tag: "{v}" },
                "https://github.com/Orange-OpenSource/hurl/releases/download/{v}/hurl-{v}-x86_64-apple-darwin.tar.gz",
                &[pin("8.1.0", "https://github.com/Orange-OpenSource/hurl/releases/download/8.1.0/hurl-8.1.0-x86_64-apple-darwin.tar.gz", None)],
            ),
        ],
        ..tool(Kind::Hurl, "hurl", "Hurl", "HTTP requests from .hurl files (API Client page)", Group::Tool)
    },
    // Before Node: an installed standalone pnpm owns the `pnpm` shim over corepack's.
    Engine {
        series_parts: 1,
        exe: "pnpm",
        files: &[("pnpm-", ".zip")],
        shims: &[shim("pnpm", "pnpm"), Shim { name: "pnpx", path: "pnpm", via: None, args: &["dlx"] }],
        // Global packages and the content-addressable store (`$PNPM_HOME/store`).
        env: &[("PNPM_HOME", "{root}/data/pnpm")],
        sources: &[
            src("windows", "x86_64", Index::Github { repo: "pnpm/pnpm", tag: "v{v}" }, "https://github.com/pnpm/pnpm/releases/download/v{v}/pnpm-win32-x64.zip", &[pin("12.26.0", "https://github.com/pnpm/pnpm/releases/download/v12.26.0/pnpm-win32-x64.zip", Some("a69c7aad32dd39eef8f1dbb0cc06d81d12e58cd77ba9aae8f2f45ebd8895bd7d"))]),
            src("linux", "x86_64", Index::Github { repo: "pnpm/pnpm", tag: "v{v}" }, "https://github.com/pnpm/pnpm/releases/download/v{v}/pnpm-linux-x64.tar.gz", &[pin("12.26.0", "https://github.com/pnpm/pnpm/releases/download/v12.26.0/pnpm-linux-x64.tar.gz", Some("1b27412c9d86763b5722a6e563c34f894e9ddcfa8f613d8778a476633b4e4402"))]),
            src("linux", "aarch64", Index::Github { repo: "pnpm/pnpm", tag: "v{v}" }, "https://github.com/pnpm/pnpm/releases/download/v{v}/pnpm-linux-arm64.tar.gz", &[pin("12.26.0", "https://github.com/pnpm/pnpm/releases/download/v12.26.0/pnpm-linux-arm64.tar.gz", Some("321767eb7939c3d09577fed77d1c0c1b0802b690000f301382ea0b9297e01c2e"))]),
            src("macos", "x86_64", Index::Github { repo: "pnpm/pnpm", tag: "v{v}" }, "https://github.com/pnpm/pnpm/releases/download/v{v}/pnpm-darwin-x64.tar.gz", &[pin("12.26.0", "https://github.com/pnpm/pnpm/releases/download/v12.26.0/pnpm-darwin-x64.tar.gz", Some("8d224eb669a321628a167a4dc0dcacbf25d3aea446b67683f8340aa7858e8805"))]),
            src("macos", "aarch64", Index::Github { repo: "pnpm/pnpm", tag: "v{v}" }, "https://github.com/pnpm/pnpm/releases/download/v{v}/pnpm-darwin-arm64.tar.gz", &[pin("12.26.0", "https://github.com/pnpm/pnpm/releases/download/v12.26.0/pnpm-darwin-arm64.tar.gz", Some("3b71a8a0cf3f1bdb8d65c2d06bf54575201ee4a62b7ec568e874af5c31022760"))]),
        ],
        ..tool(Kind::Pnpm, "pnpm", "pnpm", "Node package manager, standalone (11.x and later); package scripts still need Node.js", Group::Tool)
    },
    Engine {
        exe: "uv",
        files: &[("uv-", ".zip")],
        shims: &[shim("uv", "uv"), shim("uvx", "uvx")],
        // uv's Pythons, cache, tools and their launchers stay in glint's data, out of the registry.
        env: &[
            ("UV_CACHE_DIR", "{root}/data/uv/cache"),
            ("UV_PYTHON_INSTALL_DIR", "{root}/data/uv/python"),
            ("UV_PYTHON_BIN_DIR", "{root}/data/uv/bin"),
            ("UV_TOOL_DIR", "{root}/data/uv/tools"),
            ("UV_TOOL_BIN_DIR", "{root}/data/uv/bin"),
            ("UV_PYTHON_INSTALL_REGISTRY", "=0"),
        ],
        sources: &[
            src("windows", "x86_64", Index::Github { repo: "astral-sh/uv", tag: "{v}" }, "https://github.com/astral-sh/uv/releases/download/{v}/uv-x86_64-pc-windows-msvc.zip", &[pin("0.13.12", "https://github.com/astral-sh/uv/releases/download/0.13.12/uv-x86_64-pc-windows-msvc.zip", Some("12c4aa5774d2924cbc8b9b7a6b351951f9dfc5d7f11995742ed558434114bd1d"))]),
            src("linux", "x86_64", Index::Github { repo: "astral-sh/uv", tag: "{v}" }, "https://github.com/astral-sh/uv/releases/download/{v}/uv-x86_64-unknown-linux-gnu.tar.gz", &[pin("0.13.12", "https://github.com/astral-sh/uv/releases/download/0.13.12/uv-x86_64-unknown-linux-gnu.tar.gz", Some("0bc2e0afabc7791518b20545e54bc5dec8c401b4063ce4b5060133a73210f8ee"))]),
            src("linux", "aarch64", Index::Github { repo: "astral-sh/uv", tag: "{v}" }, "https://github.com/astral-sh/uv/releases/download/{v}/uv-aarch64-unknown-linux-gnu.tar.gz", &[pin("0.13.12", "https://github.com/astral-sh/uv/releases/download/0.13.12/uv-aarch64-unknown-linux-gnu.tar.gz", Some("33566e9a9736a658745e843cae59e9d749c46b370ec1a96394a1bbae4cfc64bc"))]),
            src("macos", "x86_64", Index::Github { repo: "astral-sh/uv", tag: "{v}" }, "https://github.com/astral-sh/uv/releases/download/{v}/uv-x86_64-apple-darwin.tar.gz", &[pin("0.13.12", "https://github.com/astral-sh/uv/releases/download/0.13.12/uv-x86_64-apple-darwin.tar.gz", Some("ed4e96c5b2c69dc1d3f0866ad5e3b659eeb6bd3e0f2dcf60b7c7d8fa39e77e72"))]),
            src("macos", "aarch64", Index::Github { repo: "astral-sh/uv", tag: "{v}" }, "https://github.com/astral-sh/uv/releases/download/{v}/uv-aarch64-apple-darwin.tar.gz", &[pin("0.13.12", "https://github.com/astral-sh/uv/releases/download/0.13.12/uv-aarch64-apple-darwin.tar.gz", Some("d905e1a64548255c3ed1235fc933e5f7d0d5b7351d2b458c715d47577fe1412c"))]),
        ],
        ..tool(Kind::Uv, "uv", "uv", "Python packages, projects and Python versions (Astral); its Pythons and cache stay in glint's data", Group::Tool)
    },
    Engine {
        exe: "nginx",
        files: &[("nginx-", ".zip")],
        shims: &[shim("nginx", "nginx")],
        ports: &[port("nginx_http", "Nginx HTTP", 8088), port("nginx_https", "Nginx HTTPS", 8448)],
        run: Run::Nginx,
        sources: &[
            Source {
                tagger: Some(nginx_branch),
                ..src(
                    "windows",
                    "x86_64",
                    Index::Scan { url: "https://nginx.org/download/", prefix: "nginx-", suffix: ".zip\"", must: "" },
                    "https://nginx.org/download/nginx-{v}.zip",
                    &[pin("1.30.8", "https://nginx.org/download/nginx-1.30.8.zip", None)],
                )
            },
            Source {
                note: SYSTEM_NOTE,
                ..src("linux", "any", Index::None, "", &[pin("1.30", "system:nginx", None)])
            },
            Source {
                note: SYSTEM_NOTE,
                ..src("macos", "any", Index::None, "", &[pin("1.30", "system:nginx", None)])
            },
        ],
        ..tool(Kind::Nginx, "nginx", "Nginx", "Web server per site; ignores .htaccess", Group::Web)
    },
    Engine {
        single: "frankenphp",
        exe: "frankenphp",
        files: &[("frankenphp-", ".zip")],
        shims: FRANKENPHP_SHIMS,
        ports: &[port("frankenphp_http", "FrankenPHP HTTP", 8090), port("frankenphp_https", "FrankenPHP HTTPS", 8453)],
        run: Run::Frankenphp,
        post: Some(super::frankenphp::layout),
        sources: &[
            Source {
                tagger: Some(frankenphp_windows_php),
                note: "PHP is built in (thread-safe, with its ext folder and php.exe); no php-cgi pool",
                ..src(
                    "windows",
                    "x86_64",
                    Index::Github { repo: "php/frankenphp", tag: "v{v}" },
                    "https://github.com/php/frankenphp/releases/download/v{v}/frankenphp-windows-x86_64.zip",
                    &[pin("1.14.0", "https://github.com/php/frankenphp/releases/download/v1.14.0/frankenphp-windows-x86_64.zip", Some("9000f7b9bd2ab0d979a3c66c3b5de3f745278e683ee1b96c53c648f4025dc01c"))],
                )
            },
            Source {
                note: "static binary; PHP and its extensions are built in",
                ..src(
                    "linux",
                    "x86_64",
                    Index::Github { repo: "php/frankenphp", tag: "v{v}" },
                    "https://github.com/php/frankenphp/releases/download/v{v}/frankenphp-linux-x86_64",
                    &[pin("1.14.0", "https://github.com/php/frankenphp/releases/download/v1.14.0/frankenphp-linux-x86_64", Some("7c4c1428aec2ead2c1394bbc09d8b24ba9a75601e6c868fd526a30080f155f31"))],
                )
            },
            Source {
                note: "static binary; PHP and its extensions are built in",
                ..src(
                    "linux",
                    "aarch64",
                    Index::Github { repo: "php/frankenphp", tag: "v{v}" },
                    "https://github.com/php/frankenphp/releases/download/v{v}/frankenphp-linux-aarch64",
                    &[pin("1.14.0", "https://github.com/php/frankenphp/releases/download/v1.14.0/frankenphp-linux-aarch64", Some("5621ea1e6a61ca2eb4ba4e30cff46b57cd4e12d41a9154cc00e522c68b1ff8f0"))],
                )
            },
            Source {
                note: "static binary; PHP and its extensions are built in",
                ..src(
                    "macos",
                    "aarch64",
                    Index::Github { repo: "php/frankenphp", tag: "v{v}" },
                    "https://github.com/php/frankenphp/releases/download/v{v}/frankenphp-mac-arm64",
                    &[pin("1.14.0", "https://github.com/php/frankenphp/releases/download/v1.14.0/frankenphp-mac-arm64", Some("cfd30243fe78d6d1f0670142236c57a0b68e50e041880a97716a4dac705f0871"))],
                )
            },
            Source {
                note: "Intel Mac builds stop at 1.13.1",
                ..src(
                    "macos",
                    "x86_64",
                    Index::Github { repo: "php/frankenphp", tag: "v{v}" },
                    "https://github.com/php/frankenphp/releases/download/v{v}/frankenphp-mac-x86_64",
                    &[pin("1.13.1", "https://github.com/php/frankenphp/releases/download/v1.13.1/frankenphp-mac-x86_64", Some("6ff01978f8bfa519c9e806d3dde549c52daff23dcfc7c677ec6d7ffd65b7117a"))],
                )
            },
        ],
        ..tool(Kind::Frankenphp, "frankenphp", "FrankenPHP", "Web server per site with PHP built in (Caddy); ignores .htaccess", Group::Web)
    },
    Engine {
        exe: "bin/mariadb",
        files: &[("mariadb-", ".zip")],
        shims: &[shim("mariadb", "bin/mariadb"), shim("mariadb-dump", "bin/mariadb-dump"), shim("mariadb-admin", "bin/mariadb-admin")],
        ports: &[port("mariadb_port", "MariaDB", 3307)],
        run: Run::Sql(&MARIADB),
        sources: &[Source {
            // The REST URL redirects to a nearby mirror; the archive is slower but permanent.
            mirrors: &["https://archive.mariadb.org/mariadb-{v}/winx64-packages/mariadb-{v}-winx64.zip"],
            ..src(
            "windows",
            "x86_64",
            Index::Mariadb { file_suffix: "-winx64.zip" },
            "https://downloads.mariadb.org/rest-api/mariadb/{v}/mariadb-{v}-winx64.zip",
            &[pin(
                "11.8.10",
                "https://downloads.mariadb.org/rest-api/mariadb/11.8.10/mariadb-11.8.10-winx64.zip",
                Some("05d04b46763ea3dc9111bfc82dc061e0a158c682a73d31ba34b13f2653c88d17"),
            )],
        )}],
        ..tool(Kind::Mariadb, "mariadb", "MariaDB", "MySQL-compatible; runs beside MySQL on its own port", Group::Database)
    },
    Engine {
        exe: "redis-server",
        files: &[("redis-", ".zip")],
        shims: &[shim("redis-cli", "redis-cli"), shim("redis-server", "redis-server")],
        ports: &[port("redis_port", "Redis", 6379)],
        run: Run::Simple(&REDIS),
        sources: &[
            Source {
                trust: Trust::Community,
                note: "community build (redis-windows/redis-windows, msys2): Redis has no official Windows build",
                ..src(
                    "windows",
                    "x86_64",
                    Index::Github { repo: "redis-windows/redis-windows", tag: "{v}" },
                    "https://github.com/redis-windows/redis-windows/releases/download/{v}/Redis-{v}-Windows-x64-msys2.zip",
                    &[pin(
                        "8.12.0",
                        "https://github.com/redis-windows/redis-windows/releases/download/8.12.0/Redis-8.12.0-Windows-x64-msys2.zip",
                        Some("867e67057399f016ca836379cfffba4f7ba6aeb410227f85c465071235f83140"),
                    )],
                )
            },
            Source {
                note: SYSTEM_NOTE,
                ..src("linux", "any", Index::None, "", &[pin("8.0", "system:redis", None)])
            },
            Source {
                note: SYSTEM_NOTE,
                ..src("macos", "any", Index::None, "", &[pin("8.0", "system:redis", None)])
            },
        ],
        ..tool(Kind::Redis, "redis", "Redis", "In-memory cache and queue", Group::Cache)
    },
    Engine {
        exe: "bin/memcached",
        files: &[("memcached-", ".zip")],
        ports: &[port("memcached_port", "Memcached", 11211)],
        run: Run::Simple(&MEMCACHED),
        sources: &[
            Source {
                trust: Trust::Community,
                note: "community build (jefyt/memcached-windows, MinGW): Memcached has no official Windows build",
                ..src(
                    "windows",
                    "x86_64",
                    Index::None,
                    "",
                    &[pin("1.6.8", "https://github.com/jefyt/memcached-windows/releases/download/1.6.8_mingw_libressl/memcached-1.6.8-win64-mingw.zip", None)],
                )
            },
            Source {
                note: SYSTEM_NOTE,
                ..src("linux", "any", Index::None, "", &[pin("1.6", "system:memcached", None)])
            },
            Source {
                note: SYSTEM_NOTE,
                ..src("macos", "any", Index::None, "", &[pin("1.6", "system:memcached", None)])
            },
        ],
        ..tool(Kind::Memcached, "memcached", "Memcached", "In-memory cache", Group::Cache)
    },
    Engine {
        exe: "mailpit",
        files: &[],
        shims: &[shim("mailpit", "mailpit")],
        ports: &[port("mailpit_smtp", "Mailpit SMTP", 1025), port("mailpit_ui", "Mailpit inbox", 8025)],
        run: Run::Simple(&MAILPIT),
        sources: &[
            src(
                "windows",
                "x86_64",
                Index::Github { repo: "axllent/mailpit", tag: "v{v}" },
                "https://github.com/axllent/mailpit/releases/download/v{v}/mailpit-windows-amd64.zip",
                &[pin("1.34.1", "https://github.com/axllent/mailpit/releases/download/v1.34.1/mailpit-windows-amd64.zip", None)],
            ),
            src(
                "linux",
                "x86_64",
                Index::Github { repo: "axllent/mailpit", tag: "v{v}" },
                "https://github.com/axllent/mailpit/releases/download/v{v}/mailpit-linux-amd64.tar.gz",
                &[pin("1.34.1", "https://github.com/axllent/mailpit/releases/download/v1.34.1/mailpit-linux-amd64.tar.gz", None)],
            ),
            src(
                "linux",
                "aarch64",
                Index::Github { repo: "axllent/mailpit", tag: "v{v}" },
                "https://github.com/axllent/mailpit/releases/download/v{v}/mailpit-linux-arm64.tar.gz",
                &[pin("1.34.1", "https://github.com/axllent/mailpit/releases/download/v1.34.1/mailpit-linux-arm64.tar.gz", None)],
            ),
            src(
                "macos",
                "x86_64",
                Index::Github { repo: "axllent/mailpit", tag: "v{v}" },
                "https://github.com/axllent/mailpit/releases/download/v{v}/mailpit-darwin-amd64.tar.gz",
                &[pin("1.34.1", "https://github.com/axllent/mailpit/releases/download/v1.34.1/mailpit-darwin-amd64.tar.gz", None)],
            ),
            src(
                "macos",
                "aarch64",
                Index::Github { repo: "axllent/mailpit", tag: "v{v}" },
                "https://github.com/axllent/mailpit/releases/download/v{v}/mailpit-darwin-arm64.tar.gz",
                &[pin("1.34.1", "https://github.com/axllent/mailpit/releases/download/v1.34.1/mailpit-darwin-arm64.tar.gz", None)],
            ),
        ],
        ..tool(Kind::Mailpit, "mailpit", "Mailpit", "Catches outgoing mail in a local inbox", Group::Mail)
    },
    Engine {
        series_parts: 1,
        exe: "node",
        files: &[("node-v", ".zip")],
        // corepack left the Node distribution in v25; its shims exist only where it is bundled.
        shims: &[
            shim("node", "node"),
            shim("npm", "npm.cmd"),
            shim("npx", "npx.cmd"),
            shim("corepack", "corepack.cmd"),
            Shim { name: "pnpm", path: "corepack.cmd", via: None, args: &["pnpm"] },
            Shim { name: "yarn", path: "corepack.cmd", via: None, args: &["yarn"] },
        ],
        sources: &[
            src(
                "windows",
                "x86_64",
                Index::Node { files: "win-x64-zip" },
                "https://nodejs.org/dist/v{v}/node-v{v}-win-x64.zip",
                &[pin("26.14.0", "https://nodejs.org/dist/v26.14.0/node-v26.14.0-win-x64.zip", None)],
            ),
            src(
                "linux",
                "x86_64",
                Index::Node { files: "linux-x64" },
                "https://nodejs.org/dist/v{v}/node-v{v}-linux-x64.tar.xz",
                &[pin("26.14.0", "https://nodejs.org/dist/v26.14.0/node-v26.14.0-linux-x64.tar.xz", None)],
            ),
            src(
                "linux",
                "aarch64",
                Index::Node { files: "linux-arm64" },
                "https://nodejs.org/dist/v{v}/node-v{v}-linux-arm64.tar.xz",
                &[pin("26.14.0", "https://nodejs.org/dist/v26.14.0/node-v26.14.0-linux-arm64.tar.xz", None)],
            ),
            src(
                "macos",
                "aarch64",
                Index::Node { files: "osx-arm64-tar" },
                "https://nodejs.org/dist/v{v}/node-v{v}-darwin-arm64.tar.gz",
                &[pin("26.14.0", "https://nodejs.org/dist/v26.14.0/node-v26.14.0-darwin-arm64.tar.gz", None)],
            ),
            src(
                "macos",
                "x86_64",
                Index::Node { files: "osx-x64-tar" },
                "https://nodejs.org/dist/v{v}/node-v{v}-darwin-x64.tar.gz",
                &[pin("26.14.0", "https://nodejs.org/dist/v26.14.0/node-v26.14.0-darwin-x64.tar.gz", None)],
            ),
        ],
        ..tool(Kind::Node, "node", "Node.js", "JavaScript runtime with npm, npx and corepack", Group::Runtime)
    },
    Engine {
        series_parts: 1,
        exe: "bin/psql",
        files: &[("postgresql-", ".zip")],
        shims: &[shim("psql", "bin/psql"), shim("pg_dump", "bin/pg_dump"), shim("pg_restore", "bin/pg_restore")],
        ports: &[port("postgres_port", "PostgreSQL", 5432)],
        run: Run::Simple(&POSTGRES),
        sources: &[
            Source {
                note: "EDB binaries zip; user postgres, trust auth on 127.0.0.1 (no password)",
                ..src(
                    "windows",
                    "x86_64",
                    Index::Scan { url: "https://www.enterprisedb.com/download-postgresql-binaries", prefix: "postgresql-", suffix: "-windows-x64-binaries.zip", must: "" },
                    "https://get.enterprisedb.com/postgresql/postgresql-{m}-windows-x64-binaries.zip",
                    &[pin("18.7", "https://get.enterprisedb.com/postgresql/postgresql-18.7-2-windows-x64-binaries.zip", None)],
                )
            },
            Source {
                trust: Trust::Community,
                note: PG_NOTE,
                ..src("linux", "x86_64", PG_INDEX, "https://github.com/theseus-rs/postgresql-binaries/releases/download/{v}/postgresql-{v}-x86_64-unknown-linux-gnu.tar.gz", &[pin("18.7.0", "https://github.com/theseus-rs/postgresql-binaries/releases/download/18.7.0/postgresql-18.7.0-x86_64-unknown-linux-gnu.tar.gz", Some("53ca01952cb581145e4fb16b6b3b675da345a82879f350707b9f65863a0642f4"))])
            },
            Source {
                trust: Trust::Community,
                note: PG_NOTE,
                ..src("linux", "aarch64", PG_INDEX, "https://github.com/theseus-rs/postgresql-binaries/releases/download/{v}/postgresql-{v}-aarch64-unknown-linux-gnu.tar.gz", &[pin("18.7.0", "https://github.com/theseus-rs/postgresql-binaries/releases/download/18.7.0/postgresql-18.7.0-aarch64-unknown-linux-gnu.tar.gz", Some("6fcf45163aa044fe58597885b0e27c4b1614c53ad088d4d0ebbbfdf5df510eaf"))])
            },
            Source {
                trust: Trust::Community,
                note: PG_NOTE,
                ..src("macos", "x86_64", PG_INDEX, "https://github.com/theseus-rs/postgresql-binaries/releases/download/{v}/postgresql-{v}-x86_64-apple-darwin.tar.gz", &[pin("18.7.0", "https://github.com/theseus-rs/postgresql-binaries/releases/download/18.7.0/postgresql-18.7.0-x86_64-apple-darwin.tar.gz", Some("9cd649259d6bf4af60a235e772c83853df215b63f4c1967c2eed7f9376aefb89"))])
            },
            Source {
                trust: Trust::Community,
                note: PG_NOTE,
                ..src("macos", "aarch64", PG_INDEX, "https://github.com/theseus-rs/postgresql-binaries/releases/download/{v}/postgresql-{v}-aarch64-apple-darwin.tar.gz", &[pin("18.7.0", "https://github.com/theseus-rs/postgresql-binaries/releases/download/18.7.0/postgresql-18.7.0-aarch64-apple-darwin.tar.gz", Some("86456c0ed99d2466524eaa074db6580cf7d748b91042e252c83eaca9a9d216e7"))])
            },
        ],
        ..tool(Kind::Postgres, "postgres", "PostgreSQL", "One data directory per version", Group::Database)
    },
    Engine {
        exe: "bin/mongod",
        files: &[
            ("mongodb-windows-x86_64-", ".zip"),
            ("mongodb-linux-x86_64-ubuntu2204-", ".tgz"),
            ("mongodb-linux-aarch64-ubuntu2204-", ".tgz"),
            ("mongodb-macos-arm64-", ".tgz"),
            ("mongodb-macos-x86_64-", ".tgz"),
        ],
        note: "installable; no service control yet (run bin/mongod yourself with --bind_ip 127.0.0.1)",
        sources: &[
            Source {
                note: "server only, about 810 MB; mongosh is a separate download",
                ..src(
                    "windows",
                    "x86_64",
                    Index::Scan { url: MONGO_INDEX, prefix: "https://fastdl.mongodb.org/windows/mongodb-windows-x86_64-", suffix: ".zip\"", must: "" },
                    "https://fastdl.mongodb.org/windows/mongodb-windows-x86_64-{v}.zip",
                    &[pin("8.0.38", "https://fastdl.mongodb.org/windows/mongodb-windows-x86_64-8.0.38.zip", None)],
                )
            },
            Source {
                note: MONGO_LINUX_NOTE,
                ..src(
                    "linux",
                    "x86_64",
                    Index::Scan { url: MONGO_INDEX, prefix: "https://fastdl.mongodb.org/linux/mongodb-linux-x86_64-ubuntu2204-", suffix: ".tgz\"", must: "" },
                    "https://fastdl.mongodb.org/linux/mongodb-linux-x86_64-ubuntu2204-{v}.tgz",
                    &[pin("8.0.40", "https://fastdl.mongodb.org/linux/mongodb-linux-x86_64-ubuntu2204-8.0.40.tgz", None)],
                )
            },
            Source {
                note: MONGO_LINUX_NOTE,
                ..src(
                    "linux",
                    "aarch64",
                    Index::Scan { url: MONGO_INDEX, prefix: "https://fastdl.mongodb.org/linux/mongodb-linux-aarch64-ubuntu2204-", suffix: ".tgz\"", must: "" },
                    "https://fastdl.mongodb.org/linux/mongodb-linux-aarch64-ubuntu2204-{v}.tgz",
                    &[pin("8.0.40", "https://fastdl.mongodb.org/linux/mongodb-linux-aarch64-ubuntu2204-8.0.40.tgz", None)],
                )
            },
            Source {
                note: MONGO_MAC_NOTE,
                ..src(
                    "macos",
                    "aarch64",
                    Index::Scan { url: MONGO_INDEX, prefix: "https://fastdl.mongodb.org/osx/mongodb-macos-arm64-", suffix: ".tgz\"", must: "" },
                    "https://fastdl.mongodb.org/osx/mongodb-macos-arm64-{v}.tgz",
                    &[pin("8.0.40", "https://fastdl.mongodb.org/osx/mongodb-macos-arm64-8.0.40.tgz", None)],
                )
            },
            Source {
                note: MONGO_MAC_NOTE,
                ..src(
                    "macos",
                    "x86_64",
                    Index::Scan { url: MONGO_INDEX, prefix: "https://fastdl.mongodb.org/osx/mongodb-macos-x86_64-", suffix: ".tgz\"", must: "" },
                    "https://fastdl.mongodb.org/osx/mongodb-macos-x86_64-{v}.tgz",
                    &[pin("8.0.40", "https://fastdl.mongodb.org/osx/mongodb-macos-x86_64-8.0.40.tgz", None)],
                )
            },
        ],
        ..tool(Kind::Mongo, "mongo", "MongoDB", "Document database", Group::Database)
    },
    Engine {
        exe: PYTHON_EXE,
        files: &[("python.", ".nupkg"), ("cpython-", ".tar.gz")],
        shims: PYTHON_SHIMS,
        sources: &[
            Source {
                note: "full Python from the official NuGet package (has venv and ensurepip; no Tcl/Tk, no py launcher)",
                ..src(
                    "windows",
                    "x86_64",
                    Index::JsonList { url: "https://api.nuget.org/v3-flatcontainer/python/index.json", key: "versions" },
                    "https://api.nuget.org/v3-flatcontainer/python/{v}/python.{v}.nupkg",
                    &[pin("3.15.2", "https://api.nuget.org/v3-flatcontainer/python/3.15.2/python.3.15.2.nupkg", None)],
                )
            },
            Source {
                note: PYTHON_NOTE,
                ..src(
                    "linux",
                    "x86_64",
                    Index::Scan { url: "https://github.com/astral-sh/python-build-standalone/releases/latest/download/SHA256SUMS", prefix: "cpython-", suffix: "-x86_64-unknown-linux-gnu-install_only_stripped.tar.gz", must: "+" },
                    "https://github.com/astral-sh/python-build-standalone/releases/download/{m+}/cpython-{m}-x86_64-unknown-linux-gnu-install_only_stripped.tar.gz",
                    &[pin("3.15.3", "https://github.com/astral-sh/python-build-standalone/releases/download/20261215/cpython-3.15.3+20261215-x86_64-unknown-linux-gnu-install_only_stripped.tar.gz", Some("8b24d2ebd7326059c68fabc9101526523421fc54b3a56e89e77b113111677da5"))],
                )
            },
            Source {
                note: PYTHON_NOTE,
                ..src(
                    "linux",
                    "aarch64",
                    Index::Scan { url: "https://github.com/astral-sh/python-build-standalone/releases/latest/download/SHA256SUMS", prefix: "cpython-", suffix: "-aarch64-unknown-linux-gnu-install_only_stripped.tar.gz", must: "+" },
                    "https://github.com/astral-sh/python-build-standalone/releases/download/{m+}/cpython-{m}-aarch64-unknown-linux-gnu-install_only_stripped.tar.gz",
                    &[pin("3.15.3", "https://github.com/astral-sh/python-build-standalone/releases/download/20261215/cpython-3.15.3+20261215-aarch64-unknown-linux-gnu-install_only_stripped.tar.gz", Some("f3cc37a6c2bc9e6e7b1dbae6c4b831a9c40721e06030b8421d0dc1669057e46d"))],
                )
            },
            Source {
                note: PYTHON_NOTE,
                ..src(
                    "macos",
                    "x86_64",
                    Index::Scan { url: "https://github.com/astral-sh/python-build-standalone/releases/latest/download/SHA256SUMS", prefix: "cpython-", suffix: "-x86_64-apple-darwin-install_only_stripped.tar.gz", must: "+" },
                    "https://github.com/astral-sh/python-build-standalone/releases/download/{m+}/cpython-{m}-x86_64-apple-darwin-install_only_stripped.tar.gz",
                    &[pin("3.15.3", "https://github.com/astral-sh/python-build-standalone/releases/download/20261215/cpython-3.15.3+20261215-x86_64-apple-darwin-install_only_stripped.tar.gz", Some("db6b7cd50c3ef04829f2d188d1ca78c4c3a5779f3dc9818229d83d08686ad198"))],
                )
            },
            Source {
                note: PYTHON_NOTE,
                ..src(
                    "macos",
                    "aarch64",
                    Index::Scan { url: "https://github.com/astral-sh/python-build-standalone/releases/latest/download/SHA256SUMS", prefix: "cpython-", suffix: "-aarch64-apple-darwin-install_only_stripped.tar.gz", must: "+" },
                    "https://github.com/astral-sh/python-build-standalone/releases/download/{m+}/cpython-{m}-aarch64-apple-darwin-install_only_stripped.tar.gz",
                    &[pin("3.15.3", "https://github.com/astral-sh/python-build-standalone/releases/download/20261215/cpython-3.15.3+20261215-aarch64-apple-darwin-install_only_stripped.tar.gz", Some("84b278fa787bc1df60ca98b94e717170ac663718e63e0babaa5777d152578646"))],
                )
            },
        ],
        ..tool(Kind::Python, "python", "Python", "Python runtime", Group::Runtime)
    },
    Engine {
        exe: "bun",
        shims: &[shim("bun", "bun")],
        env: &[("BUN_INSTALL", "{root}/data/bun")],
        sources: &[
            src("windows", "x86_64", Index::Github { repo: "oven-sh/bun", tag: "bun-v{v}" }, "https://github.com/oven-sh/bun/releases/download/bun-v{v}/bun-windows-x64.zip", &[pin("1.4.5", "https://github.com/oven-sh/bun/releases/download/bun-v1.4.5/bun-windows-x64.zip", None)]),
            src("linux", "x86_64", Index::Github { repo: "oven-sh/bun", tag: "bun-v{v}" }, "https://github.com/oven-sh/bun/releases/download/bun-v{v}/bun-linux-x64.zip", &[pin("1.4.5", "https://github.com/oven-sh/bun/releases/download/bun-v1.4.5/bun-linux-x64.zip", None)]),
            src("linux", "aarch64", Index::Github { repo: "oven-sh/bun", tag: "bun-v{v}" }, "https://github.com/oven-sh/bun/releases/download/bun-v{v}/bun-linux-aarch64.zip", &[pin("1.4.5", "https://github.com/oven-sh/bun/releases/download/bun-v1.4.5/bun-linux-aarch64.zip", None)]),
            src("macos", "x86_64", Index::Github { repo: "oven-sh/bun", tag: "bun-v{v}" }, "https://github.com/oven-sh/bun/releases/download/bun-v{v}/bun-darwin-x64.zip", &[pin("1.4.5", "https://github.com/oven-sh/bun/releases/download/bun-v1.4.5/bun-darwin-x64.zip", None)]),
            src("macos", "aarch64", Index::Github { repo: "oven-sh/bun", tag: "bun-v{v}" }, "https://github.com/oven-sh/bun/releases/download/bun-v{v}/bun-darwin-aarch64.zip", &[pin("1.4.5", "https://github.com/oven-sh/bun/releases/download/bun-v1.4.5/bun-darwin-aarch64.zip", None)]),
        ],
        ..tool(Kind::Bun, "bun", "Bun", "JavaScript runtime and package manager", Group::Runtime)
    },
    Engine {
        exe: "deno",
        shims: &[shim("deno", "deno")],
        sources: &[
            src("windows", "x86_64", Index::Github { repo: "denoland/deno", tag: "v{v}" }, "https://github.com/denoland/deno/releases/download/v{v}/deno-x86_64-pc-windows-msvc.zip", &[pin("2.9.8", "https://github.com/denoland/deno/releases/download/v2.9.8/deno-x86_64-pc-windows-msvc.zip", None)]),
            src("linux", "x86_64", Index::Github { repo: "denoland/deno", tag: "v{v}" }, "https://github.com/denoland/deno/releases/download/v{v}/deno-x86_64-unknown-linux-gnu.zip", &[pin("2.9.8", "https://github.com/denoland/deno/releases/download/v2.9.8/deno-x86_64-unknown-linux-gnu.zip", None)]),
            src("linux", "aarch64", Index::Github { repo: "denoland/deno", tag: "v{v}" }, "https://github.com/denoland/deno/releases/download/v{v}/deno-aarch64-unknown-linux-gnu.zip", &[pin("2.9.8", "https://github.com/denoland/deno/releases/download/v2.9.8/deno-aarch64-unknown-linux-gnu.zip", None)]),
            src("macos", "x86_64", Index::Github { repo: "denoland/deno", tag: "v{v}" }, "https://github.com/denoland/deno/releases/download/v{v}/deno-x86_64-apple-darwin.zip", &[pin("2.9.8", "https://github.com/denoland/deno/releases/download/v2.9.8/deno-x86_64-apple-darwin.zip", None)]),
            src("macos", "aarch64", Index::Github { repo: "denoland/deno", tag: "v{v}" }, "https://github.com/denoland/deno/releases/download/v{v}/deno-aarch64-apple-darwin.zip", &[pin("2.9.8", "https://github.com/denoland/deno/releases/download/v2.9.8/deno-aarch64-apple-darwin.zip", None)]),
        ],
        ..tool(Kind::Deno, "deno", "Deno", "JavaScript and TypeScript runtime", Group::Runtime)
    },
    Engine {
        exe: "bin/go",
        files: &[("go", ".zip")],
        shims: &[shim("go", "bin/go"), shim("gofmt", "bin/gofmt")],
        env: &[("GOROOT", "")],
        sources: &[
            src("windows", "x86_64", Index::Go { os: "windows", arch: "amd64" }, "https://go.dev/dl/go{v}.windows-amd64.zip", &[pin("1.27.4", "https://go.dev/dl/go1.27.4.windows-amd64.zip", None)]),
            src("linux", "x86_64", Index::Go { os: "linux", arch: "amd64" }, "https://go.dev/dl/go{v}.linux-amd64.tar.gz", &[pin("1.27.4", "https://go.dev/dl/go1.27.4.linux-amd64.tar.gz", None)]),
            src("linux", "aarch64", Index::Go { os: "linux", arch: "arm64" }, "https://go.dev/dl/go{v}.linux-arm64.tar.gz", &[pin("1.27.4", "https://go.dev/dl/go1.27.4.linux-arm64.tar.gz", None)]),
            src("macos", "x86_64", Index::Go { os: "darwin", arch: "amd64" }, "https://go.dev/dl/go{v}.darwin-amd64.tar.gz", &[pin("1.27.4", "https://go.dev/dl/go1.27.4.darwin-amd64.tar.gz", None)]),
            src("macos", "aarch64", Index::Go { os: "darwin", arch: "arm64" }, "https://go.dev/dl/go{v}.darwin-arm64.tar.gz", &[pin("1.27.4", "https://go.dev/dl/go1.27.4.darwin-arm64.tar.gz", None)]),
        ],
        ..tool(Kind::Go, "go", "Go", "Go toolchain", Group::Runtime)
    },
    Engine {
        exe: "zig",
        files: &[("zig-", ".zip")],
        shims: &[shim("zig", "zig")],
        env: &[("ZIG_GLOBAL_CACHE_DIR", "{root}/data/zig")],
        // URLs and sha256 come from the index; the pattern (names since 0.14.1) serves typed versions.
        sources: &[
            src("windows", "x86_64", Index::Zig { target: "x86_64-windows" }, "https://ziglang.org/download/{v}/zig-x86_64-windows-{v}.zip", &[pin("0.17.1", "https://ziglang.org/download/0.17.1/zig-x86_64-windows-0.17.1.zip", Some("b03f477a1943673e02aca0f570e8030dffd536ce1f45cbc4d3326ec31159562e"))]),
            src("linux", "x86_64", Index::Zig { target: "x86_64-linux" }, "https://ziglang.org/download/{v}/zig-x86_64-linux-{v}.tar.xz", &[pin("0.17.1", "https://ziglang.org/download/0.17.1/zig-x86_64-linux-0.17.1.tar.xz", Some("3581863e3cbcfd0fce0efc682ce7e9e93da96668a977791d356a26d2a7e9b17a"))]),
            src("linux", "aarch64", Index::Zig { target: "aarch64-linux" }, "https://ziglang.org/download/{v}/zig-aarch64-linux-{v}.tar.xz", &[pin("0.17.1", "https://ziglang.org/download/0.17.1/zig-aarch64-linux-0.17.1.tar.xz", Some("a1546d5646eb184437918d6635ca6b762a0e889eac09cef720ee7a1ed3fe7795"))]),
            src("macos", "x86_64", Index::Zig { target: "x86_64-macos" }, "https://ziglang.org/download/{v}/zig-x86_64-macos-{v}.tar.xz", &[pin("0.17.1", "https://ziglang.org/download/0.17.1/zig-x86_64-macos-0.17.1.tar.xz", Some("9af07b20319fbd0c92ee46ad23e81d6a782b1aaea2cfb8dcbff35f1d2c7ddbb7"))]),
            src("macos", "aarch64", Index::Zig { target: "aarch64-macos" }, "https://ziglang.org/download/{v}/zig-aarch64-macos-{v}.tar.xz", &[pin("0.17.1", "https://ziglang.org/download/0.17.1/zig-aarch64-macos-0.17.1.tar.xz", Some("75f1bc7a1e9852f17ec9a0c1895f767c4ec56d46bc8a834920eece1d0359dd8d"))]),
        ],
        ..tool(Kind::Zig, "zig", "Zig", "Zig compiler; zig cc builds C and C++ too", Group::Runtime)
    },
    Engine {
        single: CLOUDFLARED_FILE,
        exe: "cloudflared",
        shims: &[shim("cloudflared", "cloudflared")],
        note: "installable; no service control yet (use the cloudflared shim for a quick tunnel)",
        // Linux: the bare binary. macOS: a .tgz holding `cloudflared`.
        sources: &[
            src("windows", "x86_64", Index::Github { repo: "cloudflare/cloudflared", tag: "{v}" }, "https://github.com/cloudflare/cloudflared/releases/download/{v}/cloudflared-windows-amd64.exe", &[pin("2026.11.2", "https://github.com/cloudflare/cloudflared/releases/download/2026.11.2/cloudflared-windows-amd64.exe", None)]),
            src("linux", "x86_64", Index::Github { repo: "cloudflare/cloudflared", tag: "{v}" }, "https://github.com/cloudflare/cloudflared/releases/download/{v}/cloudflared-linux-amd64", &[pin("2026.11.2", "https://github.com/cloudflare/cloudflared/releases/download/2026.11.2/cloudflared-linux-amd64", None)]),
            src("linux", "aarch64", Index::Github { repo: "cloudflare/cloudflared", tag: "{v}" }, "https://github.com/cloudflare/cloudflared/releases/download/{v}/cloudflared-linux-arm64", &[pin("2026.11.2", "https://github.com/cloudflare/cloudflared/releases/download/2026.11.2/cloudflared-linux-arm64", None)]),
            src("macos", "x86_64", Index::Github { repo: "cloudflare/cloudflared", tag: "{v}" }, "https://github.com/cloudflare/cloudflared/releases/download/{v}/cloudflared-darwin-amd64.tgz", &[pin("2026.11.2", "https://github.com/cloudflare/cloudflared/releases/download/2026.11.2/cloudflared-darwin-amd64.tgz", None)]),
            src("macos", "aarch64", Index::Github { repo: "cloudflare/cloudflared", tag: "{v}" }, "https://github.com/cloudflare/cloudflared/releases/download/{v}/cloudflared-darwin-arm64.tgz", &[pin("2026.11.2", "https://github.com/cloudflare/cloudflared/releases/download/2026.11.2/cloudflared-darwin-arm64.tgz", None)]),
        ],
        ..tool(Kind::Cloudflared, "cloudflared", "cloudflared", "Cloudflare tunnel client", Group::Tool)
    },
    Engine {
        single: "adminer.php",
        exe: "adminer.php",
        files: &[("adminer-", ".php")],
        note: "installable; not served by the stack yet (copy adminer.php into a site folder)",
        // One PHP file, the same on every OS.
        sources: &[
            src("windows", "any", Index::Github { repo: "vrana/adminer", tag: "v{v}" }, "https://github.com/vrana/adminer/releases/download/v{v}/adminer-{v}.php", &[pin("6.3.1", "https://github.com/vrana/adminer/releases/download/v6.3.1/adminer-6.3.1.php", None)]),
            src("linux", "any", Index::Github { repo: "vrana/adminer", tag: "v{v}" }, "https://github.com/vrana/adminer/releases/download/v{v}/adminer-{v}.php", &[pin("6.3.1", "https://github.com/vrana/adminer/releases/download/v6.3.1/adminer-6.3.1.php", None)]),
            src("macos", "any", Index::Github { repo: "vrana/adminer", tag: "v{v}" }, "https://github.com/vrana/adminer/releases/download/v{v}/adminer-{v}.php", &[pin("6.3.1", "https://github.com/vrana/adminer/releases/download/v6.3.1/adminer-6.3.1.php", None)]),
        ],
        ..tool(Kind::Adminer, "adminer", "Adminer", "Database admin in one PHP file", Group::Tool)
    },
    Engine {
        exe: "caddy",
        files: &[("caddy_", ".zip")],
        shims: &[shim("caddy", "caddy")],
        note: "installable; no service control yet (not a per-site web server choice)",
        sources: &[
            src("windows", "x86_64", Index::Github { repo: "caddyserver/caddy", tag: "v{v}" }, "https://github.com/caddyserver/caddy/releases/download/v{v}/caddy_{v}_windows_amd64.zip", &[pin("2.11.9", "https://github.com/caddyserver/caddy/releases/download/v2.11.9/caddy_2.11.9_windows_amd64.zip", None)]),
            src("linux", "x86_64", Index::Github { repo: "caddyserver/caddy", tag: "v{v}" }, "https://github.com/caddyserver/caddy/releases/download/v{v}/caddy_{v}_linux_amd64.tar.gz", &[pin("2.11.9", "https://github.com/caddyserver/caddy/releases/download/v2.11.9/caddy_2.11.9_linux_amd64.tar.gz", None)]),
            src("linux", "aarch64", Index::Github { repo: "caddyserver/caddy", tag: "v{v}" }, "https://github.com/caddyserver/caddy/releases/download/v{v}/caddy_{v}_linux_arm64.tar.gz", &[pin("2.11.9", "https://github.com/caddyserver/caddy/releases/download/v2.11.9/caddy_2.11.9_linux_arm64.tar.gz", None)]),
            src("macos", "x86_64", Index::Github { repo: "caddyserver/caddy", tag: "v{v}" }, "https://github.com/caddyserver/caddy/releases/download/v{v}/caddy_{v}_mac_amd64.tar.gz", &[pin("2.11.9", "https://github.com/caddyserver/caddy/releases/download/v2.11.9/caddy_2.11.9_mac_amd64.tar.gz", None)]),
            src("macos", "aarch64", Index::Github { repo: "caddyserver/caddy", tag: "v{v}" }, "https://github.com/caddyserver/caddy/releases/download/v{v}/caddy_{v}_mac_arm64.tar.gz", &[pin("2.11.9", "https://github.com/caddyserver/caddy/releases/download/v2.11.9/caddy_2.11.9_mac_arm64.tar.gz", None)]),
        ],
        ..tool(Kind::Caddy, "caddy", "Caddy", "Web server with automatic HTTPS", Group::Web)
    },
    Engine {
        exe: "bin/dart",
        files: &[],
        shims: &[shim("dart", "bin/dart")],
        sources: &[
            src(
                "windows",
                "x86_64",
                DART_INDEX,
                "https://storage.googleapis.com/dart-archive/channels/stable/release/{v}/sdk/dartsdk-windows-x64-release.zip",
                &[pin("3.14.2", "https://storage.googleapis.com/dart-archive/channels/stable/release/3.14.2/sdk/dartsdk-windows-x64-release.zip", None)],
            ),
            src(
                "linux",
                "x86_64",
                DART_INDEX,
                "https://storage.googleapis.com/dart-archive/channels/stable/release/{v}/sdk/dartsdk-linux-x64-release.zip",
                &[pin("3.14.2", "https://storage.googleapis.com/dart-archive/channels/stable/release/3.14.2/sdk/dartsdk-linux-x64-release.zip", None)],
            ),
            src(
                "linux",
                "aarch64",
                DART_INDEX,
                "https://storage.googleapis.com/dart-archive/channels/stable/release/{v}/sdk/dartsdk-linux-arm64-release.zip",
                &[pin("3.14.2", "https://storage.googleapis.com/dart-archive/channels/stable/release/3.14.2/sdk/dartsdk-linux-arm64-release.zip", None)],
            ),
            src(
                "macos",
                "x86_64",
                DART_INDEX,
                "https://storage.googleapis.com/dart-archive/channels/stable/release/{v}/sdk/dartsdk-macos-x64-release.zip",
                &[pin("3.14.2", "https://storage.googleapis.com/dart-archive/channels/stable/release/3.14.2/sdk/dartsdk-macos-x64-release.zip", None)],
            ),
            src(
                "macos",
                "aarch64",
                DART_INDEX,
                "https://storage.googleapis.com/dart-archive/channels/stable/release/{v}/sdk/dartsdk-macos-arm64-release.zip",
                &[pin("3.14.2", "https://storage.googleapis.com/dart-archive/channels/stable/release/3.14.2/sdk/dartsdk-macos-arm64-release.zip", None)],
            ),
        ],
        ..tool(Kind::Dart, "dart", "Dart SDK", "Standalone Dart; owns the dart shim when installed", Group::Runtime)
    },
    Engine {
        exe: FLUTTER_EXE,
        files: &[("flutter_windows_", ".zip"), ("flutter_linux_", ".tar.xz"), ("flutter_macos_arm64_", ".zip"), ("flutter_macos_", ".zip")],
        shims: FLUTTER_SHIMS,
        env: &[("FLUTTER_ROOT", "")],
        // No Linux arm64: Flutter publishes no SDK archive for it.
        sources: &[
            Source {
                note: "stable channel only; about 1.9 GB per version and a deep tree (keep the data folder path short); needs git on PATH",
                ..src(
                    "windows",
                    "x86_64",
                    Index::Flutter { url: "https://storage.googleapis.com/flutter_infra_release/releases/releases_windows.json", arch: "x64" },
                    "",
                    &[pin(
                        "3.50.1",
                        "https://storage.googleapis.com/flutter_infra_release/releases/stable/windows/flutter_windows_3.50.1-stable.zip",
                        Some("33c1e3d4dd08f1136ddb9c7976cfd2b0ab20296f1565b78ba176a4cbb4e140eb"),
                    )],
                )
            },
            Source {
                note: FLUTTER_UNIX_NOTE,
                ..src(
                    "linux",
                    "x86_64",
                    Index::Flutter { url: "https://storage.googleapis.com/flutter_infra_release/releases/releases_linux.json", arch: "x64" },
                    "",
                    &[pin("3.50.4", "https://storage.googleapis.com/flutter_infra_release/releases/stable/linux/flutter_linux_3.50.4-stable.tar.xz", Some("42e2c5ae1fb14b1653570b17d5f7b30d11cc3fb412d03e695ef8150bb8abf468"))],
                )
            },
            Source {
                note: FLUTTER_UNIX_NOTE,
                ..src(
                    "macos",
                    "x86_64",
                    Index::Flutter { url: "https://storage.googleapis.com/flutter_infra_release/releases/releases_macos.json", arch: "x64" },
                    "",
                    &[pin("3.50.4", "https://storage.googleapis.com/flutter_infra_release/releases/stable/macos/flutter_macos_3.50.4-stable.zip", Some("e8bda45ddb055a6358e5d466f98390a713e52de3703980fd248e9660be03a539"))],
                )
            },
            Source {
                note: FLUTTER_UNIX_NOTE,
                ..src(
                    "macos",
                    "aarch64",
                    Index::Flutter { url: "https://storage.googleapis.com/flutter_infra_release/releases/releases_macos.json", arch: "arm64" },
                    "",
                    &[pin("3.50.4", "https://storage.googleapis.com/flutter_infra_release/releases/stable/macos/flutter_macos_arm64_3.50.4-stable.zip", Some("1a2b7f8d79929ac65234d9e779f88be6f7ef94b1244abd694637c371ed72f8ed"))],
                )
            },
        ],
        ..tool(Kind::Flutter, "flutter", "Flutter SDK", "Flutter with its bundled Dart", Group::Runtime)
    },
    Engine {
        series_parts: 1,
        exe: "bin/java",
        files: &[],
        shims: &[shim("java", "bin/java"), shim("javac", "bin/javac"), shim("jar", "bin/jar")],
        env: &[("JAVA_HOME", "")],
        post: Some(jdk_layout),
        sources: &[
            src(
                "windows",
                "x86_64",
                Index::Temurin { os: "windows", arch: "x64" },
                "",
                &[pin(
                    "21.0.13.1",
                    "https://github.com/adoptium/temurin21-binaries/releases/download/jdk-21.0.13.1%2B2/OpenJDK21U-jdk_x64_windows_hotspot_21.0.13.1_2.zip",
                    Some("bbebea1469996b276683c9299c227b294f85c847039c82633218186a4ad4fbf2"),
                )],
            ),
            src(
                "linux",
                "x86_64",
                Index::Temurin { os: "linux", arch: "x64" },
                "",
                &[pin(
                    "21.0.13.1",
                    "https://github.com/adoptium/temurin21-binaries/releases/download/jdk-21.0.13.1%2B2/OpenJDK21U-jdk_x64_linux_hotspot_21.0.13.1_2.tar.gz",
                    Some("bb8a93f9ae6e7a693b2b721e85dbeff26ae1a77447985a8d7afcdd9c7cf6222e"),
                )],
            ),
            src(
                "linux",
                "aarch64",
                Index::Temurin { os: "linux", arch: "aarch64" },
                "",
                &[pin(
                    "21.0.13.1",
                    "https://github.com/adoptium/temurin21-binaries/releases/download/jdk-21.0.13.1%2B2/OpenJDK21U-jdk_aarch64_linux_hotspot_21.0.13.1_2.tar.gz",
                    Some("8c72816a6b308842d5ed1f13e5826b69c567da4784f7238d7e800efa71fe54b1"),
                )],
            ),
            src(
                "macos",
                "x86_64",
                Index::Temurin { os: "mac", arch: "x64" },
                "",
                &[pin(
                    "21.0.13.1",
                    "https://github.com/adoptium/temurin21-binaries/releases/download/jdk-21.0.13.1%2B2/OpenJDK21U-jdk_x64_mac_hotspot_21.0.13.1_2.tar.gz",
                    Some("1b5eff1741bb83d32e2e19aade71452bb42e40f047c01d3e178d438304c9a26d"),
                )],
            ),
            src(
                "macos",
                "aarch64",
                Index::Temurin { os: "mac", arch: "aarch64" },
                "",
                &[pin(
                    "21.0.13.1",
                    "https://github.com/adoptium/temurin21-binaries/releases/download/jdk-21.0.13.1%2B2/OpenJDK21U-jdk_aarch64_mac_hotspot_21.0.13.1_2.tar.gz",
                    Some("48067f2b7c958ed104a9d8a5749be7d25220b0a356b4d2d1bcfaab3e16ad0b14"),
                )],
            ),
        ],
        ..tool(Kind::Jdk, "jdk", "Java JDK", "Eclipse Temurin (OpenJDK)", Group::Runtime)
    },
    Engine {
        series_parts: 1,
        exe: ANDROID_EXE,
        files: &[("commandlinetools-win-", ".zip"), ("commandlinetools-linux-", ".zip"), ("commandlinetools-mac_arm64-", ".zip"), ("commandlinetools-mac_x86_64-", ".zip")],
        shims: ANDROID_SHIMS,
        env: &[("ANDROID_HOME", ""), ("ANDROID_SDK_ROOT", "")],
        post: Some(android_layout),
        note: "installable only: run sdkmanager --licenses yourself to accept Google's licences; needs a JDK",
        // The tools are Java, so one Linux archive serves every arch; macOS ships one per arch.
        sources: &[
            src(
                "windows",
                "x86_64",
                Index::Scan { url: "https://dl.google.com/android/repository/repository2-3.xml", prefix: "commandlinetools-win-", suffix: "_latest.zip", must: "" },
                "https://dl.google.com/android/repository/commandlinetools-win-{v}_latest.zip",
                &[pin("15859902", "https://dl.google.com/android/repository/commandlinetools-win-15859902_latest.zip", None)],
            ),
            src(
                "linux",
                "any",
                Index::Scan { url: "https://dl.google.com/android/repository/repository2-3.xml", prefix: "commandlinetools-linux-", suffix: "_latest.zip", must: "" },
                "https://dl.google.com/android/repository/commandlinetools-linux-{v}_latest.zip",
                &[pin("17093898", "https://dl.google.com/android/repository/commandlinetools-linux-17093898_latest.zip", None)],
            ),
            src(
                "macos",
                "aarch64",
                Index::Scan { url: "https://dl.google.com/android/repository/repository2-3.xml", prefix: "commandlinetools-mac_arm64-", suffix: "_latest.zip", must: "" },
                "https://dl.google.com/android/repository/commandlinetools-mac_arm64-{v}_latest.zip",
                &[pin("17093898", "https://dl.google.com/android/repository/commandlinetools-mac_arm64-17093898_latest.zip", None)],
            ),
            src(
                "macos",
                "x86_64",
                Index::Scan { url: "https://dl.google.com/android/repository/repository2-3.xml", prefix: "commandlinetools-mac_x86_64-", suffix: "_latest.zip", must: "" },
                "https://dl.google.com/android/repository/commandlinetools-mac_x86_64-{v}_latest.zip",
                &[pin("17093898", "https://dl.google.com/android/repository/commandlinetools-mac_x86_64-17093898_latest.zip", None)],
            ),
        ],
        ..tool(Kind::AndroidTools, "android-tools", "Android command-line tools", "sdkmanager and avdmanager; the install dir is the SDK root", Group::Runtime)
    },
    Engine {
        exe: "adb",
        files: &[("platform-tools_r", ".zip")],
        shims: &[shim("adb", "adb"), shim("fastboot", "fastboot")],
        // Google builds adb for x86_64 Linux only; the macOS archive is universal.
        sources: &[
            src(
                "windows",
                "x86_64",
                Index::Scan { url: "https://dl.google.com/android/repository/repository2-3.xml", prefix: "platform-tools_r", suffix: "-win.zip", must: "" },
                "https://dl.google.com/android/repository/platform-tools_r{v}-win.zip",
                &[pin("37.0.3", "https://dl.google.com/android/repository/platform-tools_r37.0.3-win.zip", None)],
            ),
            src(
                "linux",
                "x86_64",
                Index::Scan { url: "https://dl.google.com/android/repository/repository2-3.xml", prefix: "platform-tools_r", suffix: "-linux.zip", must: "" },
                "https://dl.google.com/android/repository/platform-tools_r{v}-linux.zip",
                &[pin("37.0.3", "https://dl.google.com/android/repository/platform-tools_r37.0.3-linux.zip", None)],
            ),
            src(
                "macos",
                "any",
                Index::Scan { url: "https://dl.google.com/android/repository/repository2-3.xml", prefix: "platform-tools_r", suffix: "-darwin.zip", must: "" },
                "https://dl.google.com/android/repository/platform-tools_r{v}-darwin.zip",
                &[pin("37.0.3", "https://dl.google.com/android/repository/platform-tools_r37.0.3-darwin.zip", None)],
            ),
        ],
        ..tool(Kind::PlatformTools, "platform-tools", "Android platform-tools", "adb and fastboot", Group::Runtime)
    },
    Engine {
        exe: "rr",
        files: &[("roadrunner-", ".zip")],
        shims: &[shim("rr", "rr")],
        note: "installable; Laravel Octane starts it (php artisan octane:start --server=roadrunner)",
        sources: &[
            src(
                "windows",
                "x86_64",
                Index::Github { repo: "roadrunner-server/roadrunner", tag: "v{v}" },
                "https://github.com/roadrunner-server/roadrunner/releases/download/v{v}/roadrunner-{v}-windows-amd64.zip",
                &[pin("3.3.1", "https://github.com/roadrunner-server/roadrunner/releases/download/v3.3.1/roadrunner-3.3.1-windows-amd64.zip", Some("c459e3a898844b9a82842a0368a3f0164b2e1361bfaa7d9a8f774147e5c23a15"))],
            ),
            src(
                "linux",
                "x86_64",
                Index::Github { repo: "roadrunner-server/roadrunner", tag: "v{v}" },
                "https://github.com/roadrunner-server/roadrunner/releases/download/v{v}/roadrunner-{v}-linux-amd64.tar.gz",
                &[pin("3.3.1", "https://github.com/roadrunner-server/roadrunner/releases/download/v3.3.1/roadrunner-3.3.1-linux-amd64.tar.gz", Some("20fced31d58671a1fb96a51fa89c190a5e334174eecd647c188bb0e961323cf7"))],
            ),
            src(
                "linux",
                "aarch64",
                Index::Github { repo: "roadrunner-server/roadrunner", tag: "v{v}" },
                "https://github.com/roadrunner-server/roadrunner/releases/download/v{v}/roadrunner-{v}-linux-arm64.tar.gz",
                &[pin("3.3.1", "https://github.com/roadrunner-server/roadrunner/releases/download/v3.3.1/roadrunner-3.3.1-linux-arm64.tar.gz", Some("19836a54ff144b88dfbb661183d334359f98e3e8df79fbc1d4eb72087cb24617"))],
            ),
            src(
                "macos",
                "aarch64",
                Index::Github { repo: "roadrunner-server/roadrunner", tag: "v{v}" },
                "https://github.com/roadrunner-server/roadrunner/releases/download/v{v}/roadrunner-{v}-darwin-arm64.tar.gz",
                &[pin("3.3.1", "https://github.com/roadrunner-server/roadrunner/releases/download/v3.3.1/roadrunner-3.3.1-darwin-arm64.tar.gz", Some("4c05bd6066c3ee6e7d10bb6e89369e9462278201d824348e81b52a5d16e03e72"))],
            ),
            src(
                "macos",
                "x86_64",
                Index::Github { repo: "roadrunner-server/roadrunner", tag: "v{v}" },
                "https://github.com/roadrunner-server/roadrunner/releases/download/v{v}/roadrunner-{v}-darwin-amd64.zip",
                &[pin("3.3.1", "https://github.com/roadrunner-server/roadrunner/releases/download/v3.3.1/roadrunner-3.3.1-darwin-amd64.zip", Some("e8f4a992c567495f9190e90929081f943618f1fc709508bfdea8173908752928"))],
            ),
        ],
        ..tool(Kind::Roadrunner, "roadrunner", "RoadRunner", "PHP application server (rr) for Laravel Octane", Group::Tool)
    },
    // Toolchains through the official rustup, isolated in `apps/rust` (see `rust.rs`).
    Engine {
        versioned: false,
        exe: "cargo/bin/rustup",
        shims: &[
            shim("cargo", "cargo/bin/cargo"),
            shim("rustc", "cargo/bin/rustc"),
            shim("rustup", "cargo/bin/rustup"),
            shim("rustfmt", "cargo/bin/rustfmt"),
            shim("cargo-clippy", "cargo/bin/cargo-clippy"),
            shim("clippy-driver", "cargo/bin/clippy-driver"),
        ],
        env: &[("RUSTUP_HOME", "rustup"), ("CARGO_HOME", "cargo")],
        sources: &[
            Source {
                note: "the default x86_64-pc-windows-msvc host links with Visual Studio Build Tools (C++); stable-x86_64-pc-windows-gnu needs no Visual Studio",
                ..src("windows", "x86_64", Index::Rust, RUST_URL, RUST_WINDOWS_PINS)
            },
            src("windows", "aarch64", Index::Rust, RUST_URL, RUST_PINS),
            src("linux", "x86_64", Index::Rust, RUST_URL, RUST_PINS),
            src("linux", "aarch64", Index::Rust, RUST_URL, RUST_PINS),
            src("macos", "x86_64", Index::Rust, RUST_URL, RUST_PINS),
            src("macos", "aarch64", Index::Rust, RUST_URL, RUST_PINS),
        ],
        ..tool(Kind::Rust, "rust", "Rust", "rustc and cargo through the official rustup, kept inside glint's data", Group::Runtime)
    },
];

/// A toolchain's channel manifest: what rustup reads to install it.
const RUST_URL: &str = "https://static.rust-lang.org/dist/channel-rust-{v}.toml";
const RUST_PINS: &[Pin] = &[
    pin("stable", "https://static.rust-lang.org/dist/channel-rust-stable.toml", None),
    pin("beta", "https://static.rust-lang.org/dist/channel-rust-beta.toml", None),
    pin("nightly", "https://static.rust-lang.org/dist/channel-rust-nightly.toml", None),
];
const RUST_WINDOWS_PINS: &[Pin] = &[
    pin("stable", "https://static.rust-lang.org/dist/channel-rust-stable.toml", None),
    pin("beta", "https://static.rust-lang.org/dist/channel-rust-beta.toml", None),
    pin("nightly", "https://static.rust-lang.org/dist/channel-rust-nightly.toml", None),
    pin(super::rust::GNU, "https://static.rust-lang.org/dist/channel-rust-stable.toml", None),
];

/// Base URL of a GitHub repository (release pages, the atom feed).
pub fn github(repo: &str) -> String {
    format!("{GH}/{repo}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_has_one_row() {
        for kind in Kind::ALL {
            assert_eq!(ENGINES.iter().filter(|e| e.kind == kind).count(), 1, "{kind:?}");
        }
        assert_eq!(ENGINES.len(), Kind::ALL.len());
        let mut slugs: Vec<&str> = ENGINES.iter().map(|e| e.slug).collect();
        slugs.sort_unstable();
        slugs.dedup();
        assert_eq!(slugs.len(), ENGINES.len(), "slugs are unique");
    }

    #[test]
    fn lookups() {
        assert_eq!(get(Kind::Nginx).label, "Nginx");
        assert_eq!(port_default("nginx_http"), 8088);
        assert_eq!(port_default("mariadb_port"), 3307);
        assert_eq!(port_default("mysql_port"), 3306);
        assert_eq!(get(Kind::Node).series("26.14.0"), "26");
        assert_eq!(get(Kind::Php).series("8.3.37"), "8.3");
        assert_eq!(get(Kind::Apache).toggle(), Some("apache"));
        assert_eq!(get(Kind::Php).toggle(), None);
    }

    #[test]
    fn sources_per_os() {
        let win = |k: Kind| get(k).source_for("windows", "x86_64");
        for kind in Kind::ALL {
            assert!(win(kind).is_some(), "{kind:?} has a Windows x64 source");
        }
        assert!(get(Kind::Mariadb).source_for("linux", "x86_64").is_none());
        assert!(get(Kind::Composer).source_for("macos", "aarch64").is_some());
        assert!(get(Kind::Php).source_for("linux", "aarch64").unwrap().url.contains("fpm-linux-aarch64"));
        assert_eq!(win(Kind::Redis).unwrap().trust, Trust::Community);
        assert!(win(Kind::Redis).unwrap().note.contains("community build"));
        assert_eq!(win(Kind::Nginx).unwrap().trust, Trust::Official);
        assert_eq!(nginx_branch("1.30.8"), Some("stable"));
        assert_eq!(nginx_branch("1.31.10"), Some("mainline"));
    }

    #[test]
    fn unique_ports_and_shims() {
        let mut keys: Vec<&str> = ports().map(|(_, p)| p.key).collect();
        let mut defaults: Vec<u16> = ports().filter(|(_, p)| p.key != PHP_BASE).map(|(_, p)| p.default).collect();
        let n = keys.len();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), n);
        let n = defaults.len();
        defaults.sort_unstable();
        defaults.dedup();
        assert_eq!(defaults.len(), n, "default ports do not collide");
        // `dart` and `pnpm` are declared twice on purpose: the standalone one (first in the
        // table) owns it over Flutter's and corepack's.
        let mut names: Vec<&str> = ENGINES
            .iter()
            .filter(|e| e.kind != Kind::Flutter)
            .flat_map(|e| e.shims.iter().filter(move |s| !(e.kind == Kind::Node && s.name == "pnpm")).map(|s| s.name))
            .collect();
        let first = |name: &str| ENGINES.iter().position(|e| e.shims.iter().any(|s| s.name == name));
        assert_eq!(first("pnpm"), ENGINES.iter().position(|e| e.kind == Kind::Pnpm));
        let n = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), n);
    }

    #[test]
    fn port_collisions_across_engines() {
        let named = |over: &[(&str, u16)]| -> Vec<(String, u16)> {
            ports()
                .filter(|(_, p)| p.key != PHP_BASE)
                .map(|(_, p)| (p.label.to_string(), over.iter().find(|(k, _)| *k == p.key).map_or(p.default, |(_, v)| *v)))
                .collect()
        };
        let php = vec![String::from("8.3.37")];
        assert!(validate_ports(&named(&[]), 9100, &php).is_ok());
        let apache = APACHE_PORTS.0;
        let err = validate_ports(&named(&[("nginx_http", apache)]), 9100, &php).unwrap_err();
        assert!(err.contains("Nginx HTTP") && err.contains("Apache HTTP") && err.contains(&apache.to_string()), "{err}");
        let err = validate_ports(&named(&[("mariadb_port", 3306)]), 9100, &php).unwrap_err();
        assert!(err.contains("MariaDB") && err.contains("MySQL"), "{err}");
        let err = validate_ports(&named(&[("mailpit_ui", 6379)]), 9100, &php).unwrap_err();
        assert!(err.contains("Mailpit inbox") && err.contains("Redis"), "{err}");
        assert!(validate_ports(&named(&[("redis_port", 9931)]), 9100, &php).unwrap_err().contains("PHP 8.3.37"));
        assert!(validate_ports(&named(&[]), 65000, &php).unwrap_err().contains("65535"));
        assert!(validate_ports(&named(&[("memcached_port", 0)]), 9100, &php).is_err());
        assert_eq!((port_default("frankenphp_http"), port_default("frankenphp_https")), (8090, 8453));
        let err = validate_ports(&named(&[("frankenphp_http", 8088)]), 9100, &php).unwrap_err();
        assert!(err.contains("FrankenPHP HTTP") && err.contains("Nginx HTTP"), "{err}");
        let err = validate_ports(&named(&[("frankenphp_https", APACHE_PORTS.1)]), 9100, &php).unwrap_err();
        assert!(err.contains("FrankenPHP HTTPS") && err.contains("Apache HTTPS"), "{err}");
        assert!(validate_ports(&named(&[("frankenphp_http", 9930)]), 9100, &php).unwrap_err().contains("PHP 8.3.37"));
    }

    #[test]
    fn frankenphp_and_roadrunner_rows() {
        let fp = get(Kind::Frankenphp);
        assert!(matches!(fp.run, Run::Frankenphp) && fp.group == Group::Web && fp.toggle() == Some("frankenphp"));
        for (os, arch, asset) in [
            ("windows", "x86_64", "frankenphp-windows-x86_64.zip"),
            ("linux", "x86_64", "frankenphp-linux-x86_64"),
            ("linux", "aarch64", "frankenphp-linux-aarch64"),
            ("macos", "aarch64", "frankenphp-mac-arm64"),
            ("macos", "x86_64", "frankenphp-mac-x86_64"),
        ] {
            let source = fp.source_for(os, arch).unwrap();
            assert!(source.url.ends_with(asset), "{os} {arch}");
            assert!(source.pins[0].sha256.is_some(), "{os} {arch}");
        }
        assert_eq!(fp.source_for("macos", "x86_64").unwrap().pins[0].version, "1.13.1");
        let tag = fp.source_for("windows", "x86_64").unwrap().tagger.unwrap();
        assert_eq!((tag("1.14.0"), tag("1.12.0"), tag("1.11.3")), (Some("PHP 8.6.0"), Some("PHP 8.5.3"), None));
        assert_eq!(resolve_for(Path::new("/a"), fp.exe, false), Path::new("/a/frankenphp"));
        let rr = get(Kind::Roadrunner);
        for (os, arch) in [("windows", "x86_64"), ("linux", "x86_64"), ("linux", "aarch64"), ("macos", "aarch64"), ("macos", "x86_64")] {
            assert!(rr.source_for(os, arch).is_some_and(|s| s.pins[0].sha256.is_some()), "{os} {arch}");
        }
        assert_eq!(rr.shims[0].name, "rr");
    }

    #[test]
    fn unix_rows() {
        let php = get(Kind::Php).source_for("linux", "x86_64").unwrap();
        assert!(php.mirrors.is_empty(), "the CLI is a second part, not a fallback");
        assert_eq!(php.parts, ["https://dl.static-php.dev/static-php-cli/bulk/php-{v}-cli-linux-x86_64.tar.gz"]);
        assert!(get(Kind::Php).source_for("macos", "aarch64").unwrap().parts[0].contains("cli-macos-aarch64"));
        assert!(get(Kind::Php).source_for("windows", "x86_64").unwrap().parts.is_empty());
        for os in ["linux", "macos"] {
            for arch in ["x86_64", "aarch64"] {
                let apache = get(Kind::Apache).source_for(os, arch).unwrap();
                assert_eq!(apache.pins[0].url, "system:apache", "{os} {arch}");
                for kind in [Kind::Nginx, Kind::Redis, Kind::Memcached] {
                    let pin = &get(kind).source_for(os, arch).unwrap().pins[0];
                    assert_eq!(pin.url, format!("system:{}", get(kind).slug), "{os} {arch}");
                }
            }
        }
        for kind in [Kind::Postgres, Kind::Mongo, Kind::Python, Kind::Jdk, Kind::AndroidTools, Kind::Node] {
            for (os, arch) in [("linux", "x86_64"), ("linux", "aarch64"), ("macos", "x86_64"), ("macos", "aarch64")] {
                assert!(get(kind).source_for(os, arch).is_some(), "{kind:?} {os} {arch}");
            }
        }
        assert_eq!(get(Kind::Postgres).source_for("linux", "x86_64").unwrap().trust, Trust::Community);
        assert!(get(Kind::Flutter).source_for("linux", "aarch64").is_none() && get(Kind::Flutter).source_for("macos", "aarch64").is_some());
        assert_eq!(resolve(Path::new("/g/apps/dbx-0.6.76"), get(Kind::Dbx).exe).file_name().unwrap(), super::super::platform::exe("DBX").as_str());
        assert_eq!(dbx_launcher("squashfs-root/AppRun"), "#!/bin/sh\nexec \"$(dirname \"$0\")/squashfs-root/AppRun\" \"$@\"\n");
        let plist = "<plist><dict><key>CFBundleName</key><string>DBX</string><key>CFBundleExecutable</key>\n\t<string>dbx-desktop</string></dict></plist>";
        assert_eq!(bundle_executable(plist).as_deref(), Some("dbx-desktop"));
        assert_eq!(bundle_executable("<plist/>"), None);
    }

    #[test]
    fn jdk_bundle_layout() {
        let dest = std::env::temp_dir().join(format!("glint-jdk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dest);
        let bin = dest.join("Contents").join("Home").join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("java"), "").unwrap();
        std::fs::write(dest.join("Contents").join("Info.plist"), "").unwrap();
        jdk_layout(&dest).unwrap();
        assert!(dest.join("bin").join("java").is_file() && !dest.join("Contents").exists());
        // Windows and Linux archives already start at the JDK home: nothing to move.
        jdk_layout(&dest).unwrap();
        assert!(dest.join("bin").join("java").is_file());
        let _ = std::fs::remove_dir_all(&dest);
    }

    #[test]
    fn dbx_app_bundle_layout() {
        let dest = std::env::temp_dir().join(format!("glint-dbx-app-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dest);
        let macos = dest.join("DBX.app").join("Contents").join("MacOS");
        std::fs::create_dir_all(&macos).unwrap();
        std::fs::write(macos.join("dbx"), "").unwrap();
        std::fs::write(dest.join("DBX.app").join("Contents").join("Info.plist"), "<key>CFBundleExecutable</key><string>dbx</string>").unwrap();
        if cfg!(windows) {
            // Windows' zip carries DBX.exe; the hook leaves such a dir alone.
            std::fs::write(dest.join("DBX.exe"), "").unwrap();
            dbx_layout(&dest).unwrap();
            assert!(!dest.join("DBX").exists());
        } else {
            dbx_layout(&dest).unwrap();
            assert!(std::fs::read_to_string(dest.join("DBX")).unwrap().contains("/DBX.app/Contents/MacOS/dbx\""));
        }
        let _ = std::fs::remove_dir_all(&dest);
    }

    #[test]
    fn templates() {
        let ctx = Ctx {
            dir: PathBuf::from("D:/g/apps/mailpit-1.34.1"),
            data: PathBuf::from("D:/g/data/mailpit"),
            conf: PathBuf::from("D:/g/conf/mailpit"),
            logs: PathBuf::from("D:/g/logs"),
            ports: vec![("mailpit_smtp", 1025), ("mailpit_ui", 8025), ("redis_port", 6380)],
        };
        assert_eq!(ctx.expand("127.0.0.1:{port:mailpit_smtp}"), "127.0.0.1:1025");
        assert_eq!(ctx.expand("{data}/mailpit.db"), "D:/g/data/mailpit/mailpit.db");
        let conf = redis_conf(&ctx);
        assert!(conf[0].1.contains("bind 127.0.0.1\nport 6380\n"), "{}", conf[0].1);
        assert!(MAILPIT.args.iter().all(|a| !a.contains("0.0.0.0")));
        let exe = resolve(Path::new("D:/g/apps/node-26.14.0"), "npm.cmd");
        assert!(exe.ends_with("npm.cmd"));
        let exe = resolve(Path::new("D:/g/apps/mysql-8.4.3"), "bin/mysql");
        assert_eq!(exe.extension().and_then(|e| e.to_str()).unwrap_or(""), std::env::consts::EXE_SUFFIX.trim_start_matches('.'));
    }

    /// Zig, uv and pnpm: the upstream asset for every (os, arch), a pinned sha256, and env that
    /// keeps their caches, Pythons and stores under the env root.
    #[test]
    fn zig_uv_pnpm_rows() {
        let table: [(Kind, [&str; 5]); 3] = [
            (Kind::Zig, ["zig-x86_64-windows-{v}.zip", "zig-x86_64-linux-{v}.tar.xz", "zig-aarch64-linux-{v}.tar.xz", "zig-x86_64-macos-{v}.tar.xz", "zig-aarch64-macos-{v}.tar.xz"]),
            (Kind::Uv, ["uv-x86_64-pc-windows-msvc.zip", "uv-x86_64-unknown-linux-gnu.tar.gz", "uv-aarch64-unknown-linux-gnu.tar.gz", "uv-x86_64-apple-darwin.tar.gz", "uv-aarch64-apple-darwin.tar.gz"]),
            (Kind::Pnpm, ["pnpm-win32-x64.zip", "pnpm-linux-x64.tar.gz", "pnpm-linux-arm64.tar.gz", "pnpm-darwin-x64.tar.gz", "pnpm-darwin-arm64.tar.gz"]),
        ];
        let machines = [("windows", "x86_64"), ("linux", "x86_64"), ("linux", "aarch64"), ("macos", "x86_64"), ("macos", "aarch64")];
        for (kind, assets) in table {
            let engine = get(kind);
            for ((os, arch), asset) in machines.iter().zip(assets) {
                let source = engine.source_for(os, arch).unwrap_or_else(|| panic!("{kind:?} {os} {arch}"));
                assert!(source.url.ends_with(asset), "{kind:?} {os} {arch}: {}", source.url);
                let pin = &source.pins[0];
                assert!(pin.url.ends_with(&asset.replace("{v}", pin.version)) && pin.url.contains(pin.version), "{kind:?} {os} {arch}: {}", pin.url);
                assert_eq!(pin.sha256.map(str::len), Some(64), "{kind:?} {os} {arch}");
            }
            assert!(engine.source_for("windows", "aarch64").is_none());
        }
        assert_eq!((get(Kind::Zig).group, get(Kind::Uv).group, get(Kind::Pnpm).group), (Group::Runtime, Group::Tool, Group::Tool));
        let root = Path::new("D:/g");
        let dir = root.join("apps").join("uv-0.13.12");
        let env = super::super::shims::env_of(Kind::Uv, &dir);
        let value = |name: &str| env.iter().find(|(n, _)| *n == name).map(|(_, v)| v.clone()).unwrap();
        assert!(["UV_CACHE_DIR", "UV_PYTHON_INSTALL_DIR", "UV_PYTHON_BIN_DIR", "UV_TOOL_DIR", "UV_TOOL_BIN_DIR"].iter().all(|n| value(n).starts_with(root.join("data").join("uv"))), "{env:?}");
        assert_eq!(value("UV_PYTHON_INSTALL_REGISTRY"), PathBuf::from("0"));
        let pnpm = super::super::shims::env_of(Kind::Pnpm, &root.join("apps").join("pnpm-12.26.0"));
        assert_eq!(pnpm, [("PNPM_HOME", root.join("data").join("pnpm"))]);
        let pnpx = get(Kind::Pnpm).shims.iter().find(|s| s.name == "pnpx").unwrap();
        assert_eq!((pnpx.path, pnpx.args), ("pnpm", &["dlx"][..]));
    }
}
