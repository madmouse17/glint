//! Real `glint env` run: the built binary as a subprocess on a scratch root
//! (`%TEMP%\glint-cli\real`, kept between runs so downloads happen once). Config, data and
//! shims all live there; Mailpit is installed into it through `glint env install`.
//! Run: `cargo test --test cli_env -- --ignored --nocapture`
#![cfg(feature = "gui")]

use std::io::Read;
#[cfg(unix)]
use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::Value;

fn scratch() -> PathBuf {
    std::env::temp_dir().join("glint-cli").join("real")
}

/// Points every config/data variable of `cmd` into `root`.
fn scoped(cmd: &mut Command, root: &Path) {
    cmd.env("APPDATA", root.join("config"))
        .env("LOCALAPPDATA", root.join("local"))
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_DATA_HOME", root.join("local"))
        .stdin(Stdio::null());
    if !cfg!(windows) {
        cmd.env("HOME", root.join("home"));
    }
}

/// `glint env <args>` with every config/data variable pointing into `root`. Fails when a
/// started service keeps the CLI's output pipes open after it exits.
fn glint(root: &Path, args: &[&str]) -> (i32, String, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_glint"));
    cmd.arg("env").args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
    scoped(&mut cmd, root);
    let mut child = cmd.spawn().unwrap();
    let (tx, rx) = mpsc::channel();
    let pipes: [Box<dyn Read + Send>; 2] = [Box::new(child.stdout.take().unwrap()), Box::new(child.stderr.take().unwrap())];
    for (i, mut pipe) in pipes.into_iter().enumerate() {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let mut text = String::new();
            let _ = pipe.read_to_string(&mut text);
            let _ = tx.send((i, text));
        });
    }
    let deadline = Instant::now() + Duration::from_secs(900);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        assert!(Instant::now() < deadline, "glint env {args:?} did not exit");
        std::thread::sleep(Duration::from_millis(100));
    };
    let mut out = [String::new(), String::new()];
    for _ in 0..2 {
        let (i, text) = rx.recv_timeout(Duration::from_secs(15)).expect("a started service holds the CLI's stdout/stderr open");
        out[i] = text;
    }
    let [stdout, stderr] = out;
    println!("$ glint env {}  -> {:?}\n{stdout}{stderr}", args.join(" "), status.code());
    (status.code().unwrap_or(-1), stdout, stderr)
}

fn json(root: &Path, args: &[&str]) -> Value {
    let (code, out, _) = glint(root, args);
    assert_eq!(code, 0);
    serde_json::from_str(&out).unwrap()
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn alive(pid: u64) -> bool {
    if cfg!(windows) {
        let out = Command::new("tasklist").args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).contains(&format!("\"{pid}\""))
    } else {
        Command::new("kill").args(["-0", &pid.to_string()]).status().is_ok_and(|s| s.success())
    }
}

fn mailpit(status: &Value) -> Option<Value> {
    status["services"].as_array()?.iter().find(|s| s["key"] == "mailpit").cloned()
}

/// The mailpit shim text in `<data>/bin`.
fn shim(data: &Path) -> String {
    let name = if cfg!(windows) { "mailpit.cmd" } else { "mailpit" };
    std::fs::read_to_string(data.join("bin").join(name)).unwrap_or_default()
}

#[test]
#[ignore]
fn real_cli_mailpit() {
    let root = scratch();
    let data = root.join("data");
    let conf = if cfg!(target_os = "macos") { root.join("home/Library/Application Support/glint") } else { root.join("config").join("glint") };
    std::fs::create_dir_all(&conf).unwrap();
    // A run that failed half way left Mailpit running: stop it before the ports change.
    if conf.join("config.conf").is_file() {
        glint(&root, &["stop"]);
    }
    let (smtp, ui) = (free_port(), free_port());
    let env_root = data.display().to_string().replace('\\', "\\\\");
    std::fs::write(
        conf.join("config.conf"),
        format!("# glint config v1\nenv_root\t{env_root}\nenv_autostart\t0\nport_mailpit_smtp\t{smtp}\nport_mailpit_ui\t{ui}\n"),
    )
    .unwrap();

    // Usage errors exit 2, help 0.
    assert_eq!(glint(&root, &["frob"]).0, 2);
    assert_eq!(glint(&root, &["start", "--help"]).0, 0);
    assert_eq!(glint(&root, &["use", "mailpit", "0.0.0"]).0, 1);

    let available = json(&root, &["list", "mailpit", "--available", "--json"]);
    let versions: Vec<String> = available.as_array().unwrap().iter().filter_map(|r| r["version"].as_str().map(String::from)).collect();
    assert!(versions.len() >= 2, "two Mailpit releases known: {versions:?}");
    let (new, old) = (versions[0].clone(), versions[1].clone());
    for ver in [&old, &new] {
        assert_eq!(glint(&root, &["install", "mailpit", ver]).0, 0);
    }
    let listed = json(&root, &["list", "mailpit", "--json"]);
    let installed = listed[0]["installed"].as_array().unwrap();
    assert!(installed.iter().any(|v| v == old.as_str()) && installed.iter().any(|v| v == new.as_str()), "{listed}");

    assert_eq!(glint(&root, &["use", "mailpit", &old]).0, 0);
    assert!(shim(&data).contains(&old), "shim runs {old}: {}", shim(&data));

    // 1. start: returns although Mailpit keeps running.
    assert_eq!(glint(&root, &["start", "mailpit"]).0, 0);
    // 2. status sees it, with its pid and ports.
    let status = json(&root, &["status", "--json"]);
    let svc = mailpit(&status).expect("mailpit running");
    let pid = svc["pid"].as_u64().unwrap();
    assert_eq!(svc["version"], old.as_str());
    assert_eq!(svc["ports"], serde_json::json!([smtp, ui]));
    assert!(alive(pid));
    let deadline = Instant::now() + Duration::from_secs(15);
    while TcpStream::connect(("127.0.0.1", ui)).is_err() {
        assert!(Instant::now() < deadline, "Mailpit inbox port {ui} never opened");
        std::thread::sleep(Duration::from_millis(200));
    }
    // 3. another process still sees the same service.
    let again = json(&root, &["status", "--json"]);
    assert_eq!(mailpit(&again).and_then(|s| s["pid"].as_u64()), Some(pid));

    // 5. use switches the running version and the shim.
    assert_eq!(glint(&root, &["use", "mailpit", &new]).0, 0);
    assert!(shim(&data).contains(&new) && !shim(&data).contains(&old), "shim runs {new}: {}", shim(&data));
    let switched = json(&root, &["status", "--json"]);
    let svc = mailpit(&switched).expect("mailpit restarted on the new version");
    assert_eq!(svc["version"], new.as_str());
    let new_pid = svc["pid"].as_u64().unwrap();
    assert_ne!(new_pid, pid);
    assert!(!alive(pid), "old Mailpit {pid} stopped");

    // 4. stop: no service, ports free, no process left.
    assert_eq!(glint(&root, &["stop"]).0, 0);
    let stopped = json(&root, &["status", "--json"]);
    assert_eq!(stopped["services"], serde_json::json!([]), "{stopped}");
    assert!(!alive(new_pid), "Mailpit {new_pid} still running");
    for port in [smtp, ui] {
        assert!(TcpListener::bind(("127.0.0.1", port)).is_ok(), "port {port} still taken");
    }
    assert!(std::fs::read_dir(data.join("logs")).unwrap().flatten().all(|e| e.path().extension().is_none_or(|x| x != "pid")));
}

/// A shim in `<data>/bin`, run the way a terminal would: (exit code, stdout, stderr).
#[cfg(unix)]
fn run_shim(root: &Path, name: &str, args: &[&str]) -> (i32, String, String) {
    let mut cmd = Command::new(root.join("data").join("bin").join(name));
    cmd.args(args);
    scoped(&mut cmd, root);
    let out = cmd.output().unwrap();
    let (stdout, stderr) = (String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned());
    println!("$ {name} {}  -> {:?}\n{stdout}{stderr}", args.join(" "), out.status.code());
    (out.status.code().unwrap_or(-1), stdout, stderr)
}

/// The engines Linux and macOS install from builds of their own: PostgreSQL (initdb, start,
/// a psql query, stop), Python (ssl, sqlite, venv) and, on macOS, the JDK, whose archive is
/// an app bundle. Pinned versions, so every download is checked against its sha256.
#[cfg(unix)]
#[test]
#[ignore]
fn real_cli_unix_engines() {
    let root = std::env::temp_dir().join("glint-cli").join("unix");
    let data = root.join("data");
    let conf = if cfg!(target_os = "macos") { root.join("home/Library/Application Support/glint") } else { root.join("config").join("glint") };
    std::fs::create_dir_all(&conf).unwrap();
    if conf.join("config.conf").is_file() {
        glint(&root, &["stop"]);
    }
    let port = free_port();
    std::fs::write(conf.join("config.conf"), format!("# glint config v1\nenv_root\t{}\nenv_autostart\t0\nport_postgres_port\t{port}\n", data.display())).unwrap();

    assert_eq!(glint(&root, &["install", "postgres", "18.7.0"]).0, 0);
    assert_eq!(glint(&root, &["start", "postgres"]).0, 0);
    let status = json(&root, &["status", "--json"]);
    let svc = status["services"].as_array().unwrap().iter().find(|s| s["key"] == "postgres").cloned().expect("postgres running");
    assert_eq!(svc["ports"], serde_json::json!([port]));
    // The server answers a moment after `start` returns.
    let deadline = Instant::now() + Duration::from_secs(30);
    let version = loop {
        let (code, out, err) = run_shim(&root, "psql", &["-h", "127.0.0.1", "-p", &port.to_string(), "-U", "postgres", "-Atc", "show server_version"]);
        if code == 0 {
            break out;
        }
        assert!(Instant::now() < deadline, "psql never connected: {err}");
        std::thread::sleep(Duration::from_millis(500));
    };
    assert!(version.trim().starts_with("18.7"), "{version}");
    assert_eq!(glint(&root, &["stop"]).0, 0);
    assert_eq!(json(&root, &["status", "--json"])["services"], serde_json::json!([]));
    assert!(TcpListener::bind(("127.0.0.1", port)).is_ok(), "port {port} still taken");

    assert_eq!(glint(&root, &["install", "python", "3.15.3"]).0, 0);
    let (code, out, err) = run_shim(&root, "python", &["-c", "import ssl, sqlite3, venv, sys; print(sys.version.split()[0])"]);
    assert_eq!((code, out.trim()), (0, "3.15.3"), "{err}");
    assert_eq!(run_shim(&root, "pip", &["--version"]).0, 0);

    if cfg!(target_os = "macos") {
        assert_eq!(glint(&root, &["install", "jdk", "21.0.13.1"]).0, 0);
        let (code, _, err) = run_shim(&root, "java", &["-version"]);
        assert!(code == 0 && err.contains("21.0.13"), "java -version: {err}");
        assert!(!data.join("apps").join("jdk-21.0.13.1").join("Contents").exists(), "the bundle's Home became the install dir");
    }
}

/// `GET /` for `host` on a local port: the whole response, or what arrived before a timeout.
#[cfg(unix)]
fn http_get(port: u16, host: &str) -> String {
    let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) else {
        return String::new();
    };
    stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let _ = write!(stream, "GET / HTTP/1.0\r\nHost: {host}\r\n\r\n");
    let mut out = String::new();
    let _ = stream.read_to_string(&mut out);
    out
}

/// Nginx, Redis and Memcached have no portable Linux or macOS build: glint links the
/// packaged ones and runs them with its own config. Here: linked, started on spare ports,
/// used (a proxy site through Nginx, `redis-cli ping`, a Memcached `version`), stopped.
/// Needs the three installed, so it runs only where `GLINT_TEST_SYSTEM_ENGINES` is set.
#[cfg(unix)]
#[test]
#[ignore]
fn real_cli_system_engines() {
    if std::env::var_os("GLINT_TEST_SYSTEM_ENGINES").is_none() {
        println!("skipped: set GLINT_TEST_SYSTEM_ENGINES=1 where nginx, redis and memcached are installed");
        return;
    }
    let root = std::env::temp_dir().join("glint-cli").join("system");
    let data = root.join("data");
    let conf = if cfg!(target_os = "macos") { root.join("home/Library/Application Support/glint") } else { root.join("config").join("glint") };
    std::fs::create_dir_all(&conf).unwrap();
    if conf.join("config.conf").is_file() {
        glint(&root, &["stop"]);
    }
    // What the site proxies to: one fixed answer per connection.
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let target = upstream.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in upstream.incoming().flatten() {
            let mut request = [0u8; 2048];
            let _ = stream.read(&mut request);
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 14\r\nConnection: close\r\n\r\nglint upstream");
        }
    });
    let (redis, memcached, http, https) = (free_port(), free_port(), free_port(), free_port());
    std::fs::write(
        conf.join("config.conf"),
        format!(
            "# glint config v1\nenv_root\t{}\nenv_autostart\t0\nport_redis_port\t{redis}\nport_memcached_port\t{memcached}\nport_nginx_http\t{http}\nport_nginx_https\t{https}\n",
            data.display()
        ),
    )
    .unwrap();
    std::fs::write(conf.join("sites.tsv"), format!("system.test\t{}\t\t0\tnginx\thttp://127.0.0.1:{target}\t0\n", root.display())).unwrap();

    for engine in ["nginx", "redis", "memcached"] {
        assert_eq!(glint(&root, &["install", engine, "latest"]).0, 0, "{engine}");
        assert_eq!(glint(&root, &["start", engine]).0, 0, "{engine}");
    }
    let status = json(&root, &["status", "--json"]);
    let running: Vec<&str> = status["services"].as_array().unwrap().iter().filter_map(|s| s["key"].as_str()).collect();
    assert!(["nginx", "redis", "memcached"].iter().all(|k| running.contains(k)), "{status}");

    let deadline = Instant::now() + Duration::from_secs(20);
    let page = loop {
        let page = http_get(http, "system.test");
        if page.contains("glint upstream") {
            break page;
        }
        assert!(Instant::now() < deadline, "Nginx never served the site: {page}");
        std::thread::sleep(Duration::from_millis(300));
    };
    assert!(page.starts_with("HTTP/1.1 200"), "{page}");
    assert!(http_get(http, "nobody.test").starts_with("HTTP/1.1 404"), "an unknown host ends in the default server");
    let (code, pong, err) = run_shim(&root, "redis-cli", &["-p", &redis.to_string(), "ping"]);
    assert_eq!((code, pong.trim()), (0, "PONG"), "{err}");
    let mut cache = TcpStream::connect(("127.0.0.1", memcached)).unwrap();
    cache.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    cache.write_all(b"version\r\n").unwrap();
    let mut answer = [0u8; 64];
    let n = cache.read(&mut answer).unwrap();
    assert!(answer[..n].starts_with(b"VERSION "), "{}", String::from_utf8_lossy(&answer[..n]));
    drop(cache);

    assert_eq!(glint(&root, &["stop"]).0, 0);
    assert_eq!(json(&root, &["status", "--json"])["services"], serde_json::json!([]));
    for port in [redis, memcached, http] {
        assert!(TcpListener::bind(("127.0.0.1", port)).is_ok(), "port {port} still taken");
    }
}
