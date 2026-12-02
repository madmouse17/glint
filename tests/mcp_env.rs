//! Real `glint env mcp` run: the built binary as an MCP server over stdio on a scratch root
//! (`%TEMP%\glint-mcp\real`, kept between runs so Mailpit downloads once). Config, data and
//! client config paths all live there.
//! Run: `cargo test --test mcp_env -- --ignored --nocapture`
#![cfg(feature = "gui")]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

fn scratch() -> PathBuf {
    std::env::temp_dir().join("glint-mcp").join("real")
}

fn scratch_env(cmd: &mut Command, root: &Path) {
    cmd.env("APPDATA", root.join("config"))
        .env("LOCALAPPDATA", root.join("local"))
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_DATA_HOME", root.join("local"));
    if !cfg!(windows) {
        cmd.env("HOME", root.join("home"));
    }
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

struct Server {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<Value>,
    next: u64,
}

impl Server {
    fn spawn(root: &Path) -> Self {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_glint"));
        cmd.args(["env", "mcp"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        scratch_env(&mut cmd, root);
        let mut child = cmd.spawn().unwrap();
        let stdout = child.stdout.take().unwrap();
        let mut stderr = child.stderr.take().unwrap();
        std::thread::spawn(move || {
            let mut text = String::new();
            let _ = stderr.read_to_string(&mut text);
            eprint!("--- server stderr ---\n{text}");
        });
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let line = line.unwrap();
                // stdout carries JSON-RPC only.
                let msg: Value = serde_json::from_str(&line).unwrap_or_else(|e| panic!("not JSON on stdout ({e}): {line}"));
                assert_eq!(msg["jsonrpc"], "2.0", "{line}");
                if tx.send(msg).is_err() {
                    break;
                }
            }
        });
        let stdin = child.stdin.take();
        Self { child, stdin, lines, next: 1 }
    }

    fn send(&mut self, msg: Value) {
        let stdin = self.stdin.as_mut().unwrap();
        writeln!(stdin, "{msg}").unwrap();
        stdin.flush().unwrap();
    }

    /// The response to a request, and the notifications that came before it.
    fn request(&mut self, method: &str, params: Value, wait: Duration) -> (Value, Vec<Value>) {
        let id = self.next;
        self.next += 1;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        let deadline = Instant::now() + wait;
        let mut notes = Vec::new();
        loop {
            let msg = self.lines.recv_timeout(deadline.saturating_duration_since(Instant::now())).unwrap_or_else(|_| panic!("no answer to {method}"));
            if msg["id"] == id {
                return (msg, notes);
            }
            notes.push(msg);
        }
    }

    /// A tool's text result; panics on isError unless `ok` is false.
    fn tool(&mut self, name: &str, args: Value, ok: bool) -> (String, Vec<Value>) {
        let params = json!({"name": name, "arguments": args, "_meta": {"progressToken": format!("t-{name}")}});
        let (reply, notes) = self.request("tools/call", params, Duration::from_secs(1200));
        let result = &reply["result"];
        let text = result["content"][0]["text"].as_str().unwrap_or_else(|| panic!("{reply}")).to_string();
        println!("tools/call {name} {args} -> isError={} ({} notification(s))\n{text}", result["isError"], notes.len());
        assert_eq!(result["isError"], !ok, "{name}: {text}");
        (text, notes)
    }
}

fn mailpit(status: &Value) -> Option<Value> {
    status["services"].as_array()?.iter().find(|s| s["key"] == "mailpit").cloned()
}

#[test]
#[ignore]
fn real_mcp_mailpit() {
    let root = scratch();
    let data = root.join("data");
    let conf = if cfg!(target_os = "macos") { root.join("home/Library/Application Support/glint") } else { root.join("config").join("glint") };
    std::fs::create_dir_all(&conf).unwrap();
    let (smtp, ui) = (free_port(), free_port());
    let env_root = data.display().to_string().replace('\\', "\\\\");
    let config = format!("# glint config v1\nenv_root\t{env_root}\nenv_autostart\t0\nport_mailpit_smtp\t{smtp}\nport_mailpit_ui\t{ui}\n");

    // 1-2. initialize, tools/list, status.
    let mut server = Server::spawn(&root);
    let (init, _) = server.request("initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "mcp_env", "version": "0"}}), Duration::from_secs(10));
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18", "{init}");
    server.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    // A run that failed half way left Mailpit running: stop it before the ports change. Every
    // call reads the config again.
    if conf.join("config.conf").is_file() {
        server.tool("stop", json!({}), true);
    }
    std::fs::write(conf.join("config.conf"), config).unwrap();
    let (list, _) = server.request("tools/list", json!({}), Duration::from_secs(10));
    let names: Vec<&str> = list["result"]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
    println!("tools: {}", names.join(", "));
    assert_eq!(names.len(), 13);
    let (text, _) = server.tool("status", json!({}), true);
    let status: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(status["data_root"], data.display().to_string());

    // 3. install (with progress), start, status, tail_log, stop.
    let (text, notes) = server.tool("install", json!({"engine": "mailpit", "version": "latest"}), true);
    assert!(text.contains("installed"), "{text}");
    assert!(notes.iter().all(|n| n["method"] == "notifications/progress" && n["params"]["progressToken"] == "t-install"), "{notes:?}");
    if !text.contains("already") {
        assert!(!notes.is_empty(), "a download sends progress");
    }
    server.tool("start", json!({"engine": "mailpit"}), true);
    let (text, _) = server.tool("status", json!({}), true);
    let svc = mailpit(&serde_json::from_str(&text).unwrap()).expect("mailpit running");
    let pid = svc["pid"].as_u64().unwrap();
    assert_eq!(svc["ports"], json!([smtp, ui]));
    assert!(alive(pid));
    let deadline = Instant::now() + Duration::from_secs(15);
    while TcpStream::connect(("127.0.0.1", ui)).is_err() {
        assert!(Instant::now() < deadline, "Mailpit inbox port {ui} never opened");
        std::thread::sleep(Duration::from_millis(200));
    }
    let (log, _) = server.tool("tail_log", json!({"source": "mailpit", "lines": 5}), true);
    assert!(log.starts_with("mailpit.log (") && log.lines().count() > 1, "{log}");
    let (missing, _) = server.tool("tail_log", json!({"source": "nope"}), false);
    assert!(missing.contains("glint logs: ") && missing.contains("mailpit"), "{missing}");
    server.tool("stop", json!({"engine": "mailpit"}), true);
    let (text, _) = server.tool("status", json!({}), true);
    assert_eq!(serde_json::from_str::<Value>(&text).unwrap()["services"], json!([]), "{text}");

    // 4. nothing left: the service, its ports, its pid file.
    let deadline = Instant::now() + Duration::from_secs(10);
    while alive(pid) {
        assert!(Instant::now() < deadline, "Mailpit {pid} still running");
        std::thread::sleep(Duration::from_millis(200));
    }
    for port in [smtp, ui] {
        assert!(TcpListener::bind(("127.0.0.1", port)).is_ok(), "port {port} still taken");
    }
    assert!(std::fs::read_dir(data.join("logs")).unwrap().flatten().all(|e| e.path().extension().is_none_or(|x| x != "pid")));

    // 5. closing stdin ends the server within 2 s.
    drop(server.stdin.take());
    let closed = Instant::now();
    let code = loop {
        if let Some(status) = server.child.try_wait().unwrap() {
            break status.code();
        }
        assert!(closed.elapsed() < Duration::from_secs(2), "the server did not exit after stdin closed");
        std::thread::sleep(Duration::from_millis(20));
    };
    println!("server exited with {code:?} {} ms after stdin closed", closed.elapsed().as_millis());
    assert_eq!(code, Some(0));
    assert!(!alive(server.child.id() as u64));
}
