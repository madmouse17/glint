//! Real `glint env` run: the built binary as a subprocess on a scratch root
//! (`%TEMP%\glint-cli\real`, kept between runs so downloads happen once). Config, data and
//! shims all live there; Mailpit is installed into it through `glint env install`.
//! Run: `cargo test --test cli_env -- --ignored --nocapture`
#![cfg(feature = "gui")]

use std::io::Read;
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::Value;

fn scratch() -> PathBuf {
    std::env::temp_dir().join("glint-cli").join("real")
}

/// `glint env <args>` with every config/data variable pointing into `root`. Fails when a
/// started service keeps the CLI's output pipes open after it exits.
fn glint(root: &Path, args: &[&str]) -> (i32, String, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_glint"));
    cmd.arg("env")
        .args(args)
        .env("APPDATA", root.join("config"))
        .env("LOCALAPPDATA", root.join("local"))
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_DATA_HOME", root.join("local"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if !cfg!(windows) {
        cmd.env("HOME", root.join("home"));
    }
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
