//! `glint env mcp`: a Model Context Protocol server on stdin/stdout, newline-delimited
//! JSON-RPC 2.0, for AI agents (Claude Code, Claude Desktop, Cursor).
//!
//! Every tool is a `glint env` command (`cli::exec`) or the Logs/Databases code, run on the
//! stack as it is on disk at that call, like the CLI: pid files stay the one truth, nothing
//! is locked, and what a call starts outlives the server. A call runs on a worker with a time
//! limit, so an unanswered admin prompt cannot hang the server. stdout carries JSON-RPC only;
//! logs go to stderr, and a tool's result (a new database password) is never logged.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Write};
use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use super::super::config::Settings;
use super::cli::{self, Cmd, Out};
use super::paths::Kind;
use super::svc::svc_key;
use super::{dbtools, logview, EnvState};

const PROTOCOL: &str = "2025-06-18";
/// Older versions a client may ask for; they are echoed back.
const OLDER: [&str; 2] = ["2025-03-26", "2024-11-05"];
const MAX_LINES: u64 = 500;

pub fn serve() -> u8 {
    let (input, mut output) = match take_stdio() {
        Ok(pair) => pair,
        Err(e) => {
            eprintln!("glint env mcp: could not take stdin/stdout: {e}");
            return 1;
        }
    };
    eprintln!("glint env mcp: ready (MCP {PROTOCOL}); close stdin to stop");
    for line in BufReader::new(input).split(b'\n') {
        let Ok(line) = line else { break };
        let line = String::from_utf8_lossy(&line);
        let mut gone = false;
        if !line.trim().is_empty() {
            handle(&line, &mut |msg| gone |= writeln!(output, "{msg}").and_then(|_| output.flush()).is_err());
        }
        if gone {
            eprintln!("glint env mcp: the client closed stdout");
            break;
        }
    }
    0
}

/// One line from the client: progress notifications, then the response (none for a notification).
fn handle(line: &str, send: &mut dyn FnMut(Value)) {
    let msg: Value = match serde_json::from_str(line) {
        Ok(msg) => msg,
        Err(e) => return send(error(Value::Null, -32700, &format!("Parse error: {e}"))),
    };
    if msg.is_array() {
        return send(error(Value::Null, -32600, "Invalid Request: batches are not supported"));
    }
    let id = msg.get("id").cloned();
    let method = msg.get("method").and_then(Value::as_str);
    let valid = msg.get("jsonrpc") == Some(&json!("2.0")) && method.is_some() && id.as_ref().is_none_or(|id| id.is_string() || id.is_number());
    match (valid, id) {
        // Responses to us (we send no requests) and notifications (initialized, cancelled).
        (_, None) => {}
        (false, Some(id)) => {
            if msg.get("result").is_none() && msg.get("error").is_none() {
                send(error(if id.is_string() || id.is_number() { id } else { Value::Null }, -32600, "Invalid Request"));
            }
        }
        (true, Some(id)) => {
            let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));
            let reply = match method.unwrap_or_default() {
                "initialize" => Ok(initialize(&params)),
                "ping" => Ok(json!({})),
                "tools/list" => Ok(json!({ "tools": TOOLS.iter().map(Tool::schema).collect::<Vec<_>>() })),
                "tools/call" => call(&params, send),
                other => Err((-32601, format!("Method not found: {other}"))),
            };
            send(match reply {
                Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
                Err((code, text)) => error(id, code, &text),
            });
        }
    }
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn initialize(params: &Value) -> Value {
    let asked = params["protocolVersion"].as_str().unwrap_or_default();
    json!({
        "protocolVersion": if OLDER.contains(&asked) { asked } else { PROTOCOL },
        "capabilities": {"tools": {"listChanged": false}},
        "serverInfo": {"name": "glint", "title": "glint dev stack", "version": env!("CARGO_PKG_VERSION")},
        "instructions": "Manages the local glint dev stack (PHP, web servers, databases, Mailpit and more) on this machine. Start with status.",
    })
}

// ---- tools --------------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum Hint {
    Read,
    Write,
    Destructive,
}

/// (name, type, required, description). Type: string, boolean, integer (a line count) or
/// `enum:a,b`.
type Arg = (&'static str, &'static str, bool, &'static str);

struct Tool {
    name: &'static str,
    about: &'static str,
    hint: Hint,
    args: &'static [Arg],
}

const ENGINE_OPT: Arg = ("engine", "string", false, "Engine slug such as php, mysql, redis or mailpit; omit for the whole stack");
const ENGINE: Arg = ("engine", "string", true, "Engine slug such as php, mysql, redis or mailpit");
const PRIVILEGED: &str = "The hosts file change shows an administrator prompt (UAC, polkit or the macOS password dialog) that the user must approve.";

const TOOLS: &[Tool] = &[
    Tool { name: "status", about: "Installed engines, running services (pid, ports) and sites of the glint stack.", hint: Hint::Read, args: &[] },
    Tool {
        name: "list_engines",
        about: "Installed versions per engine and the active one; with available, the releases glint can install.",
        hint: Hint::Read,
        args: &[("engine", "string", false, "Only this engine"), ("available", "boolean", false, "List installable releases (may refresh the list from the network)")],
    },
    Tool { name: "list_sites", about: "The sites: host, address, folder, PHP version, web server, HTTPS and proxy target.", hint: Hint::Read, args: &[] },
    Tool { name: "doctor", about: "glint's Doctor checks (ports, PATH, hosts file, certificates) with level, title and detail.", hint: Hint::Read, args: &[] },
    Tool { name: "start", about: "Start the whole stack, or one service engine on its active version.", hint: Hint::Write, args: &[ENGINE_OPT] },
    Tool { name: "stop", about: "Stop the whole stack, or every running version of one service engine.", hint: Hint::Destructive, args: &[ENGINE_OPT] },
    Tool { name: "restart", about: "Stop, then start the whole stack or one service engine.", hint: Hint::Destructive, args: &[ENGINE_OPT] },
    Tool {
        name: "use_version",
        about: "Make an installed version the active one: the shims are rewritten and a running server restarts on it.",
        hint: Hint::Write,
        args: &[ENGINE, ("version", "string", true, "An installed version")],
    },
    Tool {
        name: "install",
        about: "Download and install a version. Blocks until done (at most 30 minutes) and sends notifications/progress when the request has a progressToken.",
        hint: Hint::Write,
        args: &[ENGINE, ("version", "string", true, "A version from list_engines with available, or latest")],
    },
    Tool {
        name: "add_site",
        about: "Add a site for a project folder. The hosts file change shows an administrator prompt (UAC, polkit or the macOS password dialog) that the user must approve.",
        hint: Hint::Write,
        args: &[
            ("folder", "string", true, "Absolute path of the project folder"),
            ("host", "string", false, "Host name; default <folder name>.test"),
            ("php", "string", false, "An installed PHP version; default the active one"),
            ("web", "enum:apache,nginx,frankenphp", false, "Web server"),
            ("ssl", "boolean", false, "HTTPS with a mkcert certificate"),
        ],
    },
    Tool {
        name: "remove_site",
        about: "Remove a site; the project folder stays. The hosts file change shows an administrator prompt that the user must approve.",
        hint: Hint::Destructive,
        args: &[("host", "string", true, "The site's host name")],
    },
    Tool {
        name: "tail_log",
        about: "The last lines of a glint service log (such as mailpit or apache) or of a site's newest framework log (by host). Passwords, APP_KEY and bearer tokens are redacted.",
        hint: Hint::Read,
        args: &[("source", "string", true, "A log name or a site host"), ("lines", "integer", false, "Lines from the end, 1-500; default 100")],
    },
    Tool {
        name: "create_database",
        about: "Create a database on the running MySQL, MariaDB or PostgreSQL, optionally with a user that owns it. The generated password is in this result only; glint does not keep it.",
        hint: Hint::Write,
        args: &[
            ("engine", "enum:mysql,mariadb,postgres", true, "The database server"),
            ("name", "string", true, "Database name: letters, digits, _ or -"),
            ("user", "string", false, "Also create this user, with a generated password"),
        ],
    },
];

impl Tool {
    fn schema(&self) -> Value {
        let mut props = Map::new();
        for (name, ty, _, about) in self.args {
            let prop = match (ty.strip_prefix("enum:"), *ty) {
                (Some(list), _) => json!({"type": "string", "enum": list.split(',').collect::<Vec<_>>(), "description": about}),
                (None, "integer") => json!({"type": "integer", "minimum": 1, "maximum": MAX_LINES, "description": about}),
                (None, ty) => json!({"type": ty, "description": about}),
            };
            props.insert(name.to_string(), prop);
        }
        let required: Vec<&str> = self.args.iter().filter(|a| a.2).map(|a| a.0).collect();
        let annotations = match self.hint {
            Hint::Read => json!({"readOnlyHint": true}),
            Hint::Write => json!({"readOnlyHint": false, "destructiveHint": false}),
            Hint::Destructive => json!({"readOnlyHint": false, "destructiveHint": true}),
        };
        json!({
            "name": self.name,
            "description": self.about,
            "inputSchema": {"type": "object", "properties": props, "required": required, "additionalProperties": false},
            "annotations": annotations,
        })
    }

    fn check(&self, args: &Map<String, Value>) -> Result<(), String> {
        for key in args.keys() {
            if !self.args.iter().any(|a| a.0 == key) {
                let names: Vec<&str> = self.args.iter().map(|a| a.0).collect();
                return Err(format!("{} does not take '{key}' (arguments: {})", self.name, if names.is_empty() { String::from("none") } else { names.join(", ") }));
            }
        }
        for (name, ty, required, _) in self.args {
            let ok = match (args.get(*name), ty.strip_prefix("enum:"), *ty) {
                (None, ..) => !required,
                (Some(v), Some(list), _) => v.as_str().is_some_and(|s| list.split(',').any(|x| x == s)),
                (Some(v), None, "boolean") => v.is_boolean(),
                (Some(v), None, "integer") => v.as_u64().is_some_and(|n| (1..=MAX_LINES).contains(&n)),
                (Some(v), None, _) => v.is_string(),
            };
            if !ok {
                let want = ty.strip_prefix("enum:").map_or(ty.replace("integer", "integer 1-500"), |l| format!("one of {l}"));
                return Err(format!("{}: '{name}' {}, {want}", self.name, if args.contains_key(*name) { "must be" } else { "is required" }));
            }
        }
        Ok(())
    }
}

enum Job {
    Cli(Cmd),
    Log { source: String, lines: usize },
    Db { engine: String, name: String, user: Option<String> },
}

/// A checked call as a command.
fn job(name: &str, a: &Map<String, Value>) -> Result<Job, String> {
    let s = |k: &str| a.get(k).and_then(Value::as_str).map(str::to_string);
    let b = |k: &str| a.get(k).and_then(Value::as_bool).unwrap_or(false);
    let req = |k: &str| s(k).unwrap_or_default();
    Ok(Job::Cli(match name {
        "status" => Cmd::Status { json: true },
        "list_engines" => Cmd::List { engine: s("engine"), available: b("available"), json: true },
        "list_sites" => Cmd::Sites { json: true },
        "doctor" => Cmd::Doctor { json: true },
        "start" => Cmd::Start(s("engine")),
        "stop" => Cmd::Stop(s("engine")),
        "restart" => Cmd::Restart(s("engine")),
        "use_version" => Cmd::Use(req("engine"), req("version")),
        "install" => Cmd::Install(req("engine"), req("version")),
        "add_site" => {
            let folder = req("folder");
            if !Path::new(&folder).is_absolute() {
                return Err(format!("folder must be an absolute path, not {folder}"));
            }
            Cmd::SiteAdd { folder, host: s("host"), php: s("php"), web: s("web"), ssl: b("ssl") }
        }
        "remove_site" => Cmd::SiteRm(req("host")),
        "tail_log" => return Ok(Job::Log { source: req("source"), lines: a.get("lines").and_then(Value::as_u64).unwrap_or(100) as usize }),
        "create_database" => return Ok(Job::Db { engine: req("engine"), name: req("name"), user: s("user") }),
        other => return Err(format!("unknown tool {other}")),
    }))
}

fn call(params: &Value, send: &mut dyn FnMut(Value)) -> Result<Value, (i64, String)> {
    let name = params["name"].as_str().ok_or((-32602, String::from("tools/call needs params.name")))?;
    let tool = TOOLS.iter().find(|t| t.name == name).ok_or((-32602, format!("Unknown tool: {name}")))?;
    let args = match params.get("arguments") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(args)) => args.clone(),
        Some(_) => return Ok(result(Err(String::from("arguments must be an object")))),
    };
    let job = match tool.check(&args).and_then(|_| job(name, &args)) {
        Ok(job) => job,
        Err(e) => return Ok(result(Err(e))),
    };
    eprintln!("glint env mcp: {name}");
    let token = params.pointer("/_meta/progressToken").cloned();
    Ok(result(run(name, job, token, send)))
}

fn result(outcome: Result<String, String>) -> Value {
    let (text, failed) = match outcome {
        Ok(text) => (text, false),
        Err(e) => (e, true),
    };
    json!({"content": [{"type": "text", "text": text}], "isError": failed})
}

enum Msg {
    Step(String),
    Done(Result<String, String>),
}

/// Runs the job on a worker, relaying its steps as progress, until it ends or its time is up.
/// A late job goes on in the background; a panic is an error result, not a dead server.
fn run(name: &str, job: Job, token: Option<Value>, send: &mut dyn FnMut(Value)) -> Result<String, String> {
    let secs = match name {
        "install" => 30 * 60,
        "start" | "restart" => 6 * 60,
        _ => 2 * 60,
    };
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let steps = tx.clone();
        let done = cli::with_env(|env, settings| execute(env, settings, job, &mut |step| drop(steps.send(Msg::Step(step)))));
        let _ = tx.send(Msg::Done(done));
    });
    let deadline = Instant::now() + Duration::from_secs(secs);
    let mut n = 0;
    loop {
        match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(Msg::Step(step)) => {
                eprintln!("glint env mcp: {step}");
                if let Some(token) = &token {
                    n += 1;
                    send(json!({"jsonrpc": "2.0", "method": "notifications/progress", "params": {"progressToken": token, "progress": n, "message": step}}));
                }
            }
            Ok(Msg::Done(done)) => return done,
            Err(RecvTimeoutError::Disconnected) => return Err(format!("{name} failed inside glint (see the server's stderr)")),
            Err(RecvTimeoutError::Timeout) => {
                let late = format!("{name} did not finish within {} minutes and goes on in the background", secs / 60);
                return Err(match name {
                    "add_site" | "remove_site" => format!("{late}. The site list is saved; {PRIVILEGED} Ask the user to approve it, then check list_sites."),
                    _ => format!("{late}; check status later."),
                });
            }
        }
    }
}

fn execute(env: &mut EnvState, settings: &mut Settings, job: Job, progress: &mut dyn FnMut(String)) -> Result<String, String> {
    match job {
        Job::Cli(cmd) => Ok(match cli::exec(env, settings, cmd, progress)? {
            Out::Data(value, _) => serde_json::to_string_pretty(&value).unwrap_or_default(),
            Out::Text(text) => text,
        }),
        Job::Log { source, lines } => tail_log(env, &source, lines),
        Job::Db { engine, name, user } => create_database(env, &engine, &name, user.as_deref()),
    }
}

/// A glint log by name (with or without `.log`) or a site's newest framework log by host.
fn tail_log(env: &EnvState, source: &str, lines: usize) -> Result<String, String> {
    let (glint, sites) = env.log_sources();
    let src = match sites.iter().find(|(host, _)| host.eq_ignore_ascii_case(source)) {
        Some((host, files)) => files.first().ok_or(format!("{host} has no framework log (storage/logs, writable/logs or application/logs)"))?,
        None => glint.iter().find(|s| s.label == source || s.label.strip_suffix(".log") == Some(source)).ok_or_else(|| {
            let logs: Vec<&str> = glint.iter().map(|s| s.label.strip_suffix(".log").unwrap_or(&s.label)).collect();
            let hosts: Vec<&str> = sites.iter().map(|(host, _)| host.as_str()).collect();
            format!("no log '{source}'. glint logs: {}. Sites: {}", or_none(&logs), or_none(&hosts))
        })?,
    };
    let text = logview::tail_text(&src.path, logview::WINDOW);
    let all: Vec<&str> = text.lines().collect();
    let tail = &all[all.len().saturating_sub(lines)..];
    let mut out = format!("{} ({}), last {} line(s):\n", src.label, src.path.display(), tail.len());
    for line in tail {
        out.push_str(&redact(line));
        out.push('\n');
    }
    Ok(out)
}

fn or_none(list: &[&str]) -> String {
    if list.is_empty() {
        String::from("none")
    } else {
        list.join(", ")
    }
}

/// Values after `password=`, `APP_KEY:`, `"secret" => '...'` and the like, bearer tokens and
/// the password in `scheme://user:password@host` become `[redacted]`.
fn redact(line: &str) -> String {
    const KEYS: [&str; 6] = ["password", "passwd", "app_key", "secret", "api_key", "token"];
    let lower = line.to_ascii_lowercase();
    let b = lower.as_bytes();
    let stop = |c: u8| c.is_ascii_whitespace() || b"\"'`,;&}<>)".contains(&c);
    let value_end = |mut i: usize| {
        while i < b.len() && !stop(b[i]) {
            i += 1;
        }
        i
    };
    let mut cuts: Vec<(usize, usize)> = Vec::new();
    for key in KEYS {
        for (at, _) in lower.match_indices(key) {
            let mut i = at + key.len();
            // `password_confirmation=`, but not `TokenMismatchException:`.
            if b.get(i) == Some(&b'_') {
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                    i += 1;
                }
            }
            while i < b.len() && b" \"'".contains(&b[i]) {
                i += 1;
            }
            if i >= b.len() || !(b[i] == b'=' || (b[i] == b':' && b.get(i + 1) != Some(&b':'))) {
                continue;
            }
            i += 1;
            while i < b.len() && b" >\"'".contains(&b[i]) {
                i += 1;
            }
            // A quoted value runs to its closing quote, spaces included.
            let end = match b[i - 1] {
                q @ (b'"' | b'\'') => lower[i..].find(q as char).map_or(b.len(), |p| i + p),
                _ => value_end(i),
            };
            cuts.push((i, end));
        }
    }
    for (at, _) in lower.match_indices("bearer ") {
        let mut i = at + 7;
        while i < b.len() && b[i] == b' ' {
            i += 1;
        }
        cuts.push((i, value_end(i)));
    }
    for (at, _) in lower.match_indices("://") {
        let host_end = value_end(at + 3).min(lower[at + 3..].find('/').map_or(usize::MAX, |p| at + 3 + p));
        if let Some(userinfo) = lower[at + 3..host_end].rfind('@').map(|p| &lower[at + 3..at + 3 + p]) {
            if let Some(colon) = userinfo.find(':') {
                cuts.push((at + 3 + colon + 1, at + 3 + userinfo.len()));
            }
        }
    }
    cuts.retain(|(from, to)| to > from);
    cuts.sort_unstable();
    let mut out = String::with_capacity(line.len());
    let mut pos = 0;
    for (from, to) in cuts {
        if from < pos {
            pos = pos.max(to);
            continue;
        }
        out.push_str(&line[pos..from]);
        out.push_str("[redacted]");
        pos = to;
    }
    out.push_str(&line[pos..]);
    out
}

/// On the running MySQL/MariaDB (as root with glint's empty password) or PostgreSQL.
fn create_database(env: &mut EnvState, engine: &str, name: &str, user: Option<&str>) -> Result<String, String> {
    let kind = cli::kind_of(engine)?;
    dbtools::valid_db(name)?;
    if let Some(user) = user {
        dbtools::valid_user(user)?;
    }
    let ver = env.versions(kind).into_iter().find(|v| env.version_running(kind, v)).ok_or_else(|| format!("{} is not running; start it first", kind.label()))?;
    env.dbtools.pws.entry(svc_key(kind, &ver)).or_default();
    let conn = env.db_conn(kind, &ver).ok_or_else(|| format!("{} {ver} has no client tools", kind.label()))?;
    let pw = user.map(|_| dbtools::new_password());
    conn.sql(None, &conn.create_sql(name, user.zip(pw.as_deref()))).map_err(|e| match kind {
        Kind::Postgres => e,
        _ => format!("{e} (glint connects as root with an empty password; with a root password set, create it on the Databases card in glint)"),
    })?;
    let mut out = json!({"engine": kind.slug(), "version": ver, "database": name, "host": "127.0.0.1", "port": conn.port});
    if let (Some(user), Some(pw)) = (user, pw) {
        out["user"] = json!(user);
        out["password"] = json!(pw);
        out["note"] = json!("The password is shown only here; glint does not store it.");
    }
    Ok(serde_json::to_string_pretty(&out).unwrap_or_default())
}

// ---- stdio --------------------------------------------------------------------------------

/// The protocol's stdin and stdout, private to this process: the standard handles become NUL
/// and stderr, so a child process or a stray print can neither read a request nor write into
/// the JSON-RPC stream, and the kept handles are not inherited.
#[cfg(windows)]
fn take_stdio() -> io::Result<(File, File)> {
    use std::os::windows::io::{FromRawHandle, IntoRawHandle, RawHandle};
    #[link(name = "kernel32")]
    extern "system" {
        fn GetStdHandle(which: u32) -> isize;
        fn SetStdHandle(which: u32, handle: isize) -> i32;
    }
    // STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE: (DWORD)-10, -11, -12.
    let (std_in, std_out, std_err) = (-10i32 as u32, -11i32 as u32, -12i32 as u32);
    let nul = File::open("NUL")?.into_raw_handle() as isize;
    unsafe {
        let (input, output) = (GetStdHandle(std_in), GetStdHandle(std_out));
        if input == 0 || input == -1 || output == 0 || output == -1 {
            return Err(io::Error::other("no standard input or output"));
        }
        SetStdHandle(std_in, nul);
        SetStdHandle(std_out, GetStdHandle(std_err));
        Ok((File::from_raw_handle(input as RawHandle), File::from_raw_handle(output as RawHandle)))
    }
}

#[cfg(not(windows))]
fn take_stdio() -> io::Result<(File, File)> {
    use std::os::unix::io::{AsRawFd, FromRawFd};
    extern "C" {
        fn dup(fd: i32) -> i32;
        fn dup2(from: i32, to: i32) -> i32;
        fn fcntl(fd: i32, cmd: i32, ...) -> i32;
    }
    // Linux and macOS agree on F_SETFD = 2 and FD_CLOEXEC = 1.
    let nul = File::open("/dev/null")?;
    unsafe {
        let (input, output) = (dup(0), dup(1));
        if input < 0 || output < 0 {
            return Err(io::Error::last_os_error());
        }
        fcntl(input, 2, 1);
        fcntl(output, 2, 1);
        if dup2(nul.as_raw_fd(), 0) < 0 || dup2(2, 1) < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((File::from_raw_fd(input), File::from_raw_fd(output)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn replies(line: &str) -> Vec<Value> {
        let mut out = Vec::new();
        handle(line, &mut |v| out.push(v));
        out
    }

    fn one(line: &str) -> Value {
        let mut out = replies(line);
        assert_eq!(out.len(), 1, "{line} -> {out:?}");
        out.remove(0)
    }

    #[test]
    fn framing() {
        let init = one(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}"#);
        assert_eq!(init["id"], 1);
        assert_eq!(init["result"]["protocolVersion"], PROTOCOL);
        assert_eq!(init["result"]["serverInfo"]["name"], "glint");
        assert!(init["result"]["capabilities"]["tools"].is_object());
        let old = one(r#"{"jsonrpc":"2.0","id":"a","method":"initialize","params":{"protocolVersion":"2024-11-05"}}"#);
        assert_eq!((old["id"].as_str(), old["result"]["protocolVersion"].as_str()), (Some("a"), Some("2024-11-05")));
        let odd = one(r#"{"jsonrpc":"2.0","id":2,"method":"initialize","params":{"protocolVersion":"1999-01-01"}}"#);
        assert_eq!(odd["result"]["protocolVersion"], PROTOCOL);

        // Notifications and responses get nothing back.
        assert!(replies(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).is_empty());
        assert!(replies(r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":3}}"#).is_empty());
        assert!(replies(r#"{"jsonrpc":"2.0","id":9,"result":{}}"#).is_empty());

        assert_eq!(one(r#"{"jsonrpc":"2.0","id":3,"method":"ping"}"#)["result"], json!({}));
        let unknown = one(r#"{"jsonrpc":"2.0","id":4,"method":"resources/list"}"#);
        assert_eq!((unknown["id"].as_i64(), unknown["error"]["code"].as_i64()), (Some(4), Some(-32601)));
        let bad = one("{not json");
        assert_eq!((bad["id"].clone(), bad["error"]["code"].as_i64()), (Value::Null, Some(-32700)));
        let batch = one(r#"[{"jsonrpc":"2.0","id":5,"method":"ping"}]"#);
        assert_eq!(batch["error"]["code"], -32600);
        assert_eq!(one(r#"{"jsonrpc":"1.0","id":6,"method":"ping"}"#)["error"]["code"], -32600);
        assert_eq!(one(r#"{"jsonrpc":"2.0","id":7}"#)["error"]["code"], -32600);
        let obj_id = one(r#"{"jsonrpc":"2.0","id":{},"method":"ping"}"#);
        assert_eq!((obj_id["id"].clone(), obj_id["error"]["code"].as_i64()), (Value::Null, Some(-32600)));
    }

    /// Checked before anything loads: no stack is touched.
    #[test]
    fn bad_calls() {
        let unknown = one(r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"rm_rf","arguments":{}}}"#);
        assert_eq!(unknown["error"]["code"], -32602);
        for (args, says) in [
            (r#"{"engine":"php"}"#, "'version' is required"),
            (r#"{"engine":"php","version":"8.3","x":1}"#, "does not take 'x'"),
            (r#"{"engine":5,"version":"8.3"}"#, "'engine' must be"),
        ] {
            let r = one(&format!(r#"{{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{{"name":"install","arguments":{args}}}}}"#));
            assert_eq!(r["result"]["isError"], true, "{r}");
            assert!(r["result"]["content"][0]["text"].as_str().unwrap().contains(says), "{r}");
        }
        let lines = one(r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"tail_log","arguments":{"source":"x","lines":501}}}"#);
        assert_eq!(lines["result"]["isError"], true);
        let engine = one(r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"create_database","arguments":{"engine":"redis","name":"x"}}}"#);
        assert!(engine["result"]["content"][0]["text"].as_str().unwrap().contains("one of mysql,mariadb,postgres"), "{engine}");
        let relative = one(r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"add_site","arguments":{"folder":"app"}}}"#);
        assert!(relative["result"]["content"][0]["text"].as_str().unwrap().contains("absolute"), "{relative}");
    }

    #[test]
    fn tools_list_schemas() {
        let list = one(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#);
        let tools = list["result"]["tools"].as_array().unwrap();
        let mut names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names.len(), 13);
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), 13, "unique names");
        for t in tools {
            let name = t["name"].as_str().unwrap();
            assert!(name.chars().all(|c| c.is_ascii_lowercase() || c == '_'), "{name}");
            assert!(!t["description"].as_str().unwrap().is_empty());
            let schema = &t["inputSchema"];
            assert_eq!(schema["type"], "object");
            let props = schema["properties"].as_object().unwrap();
            for req in schema["required"].as_array().unwrap() {
                assert!(props.contains_key(req.as_str().unwrap()), "{name}: {req}");
            }
            for (key, prop) in props {
                let ty = prop["type"].as_str().unwrap();
                assert!(["string", "boolean", "integer"].contains(&ty), "{name}.{key}: {ty}");
                assert!(prop["description"].is_string());
            }
            let ro = t["annotations"]["readOnlyHint"].as_bool().unwrap();
            let destructive = t["annotations"]["destructiveHint"].as_bool();
            assert!(ro != destructive.is_some(), "{name}: read-only tools carry no destructiveHint");
            // The tool runs a real command: its name maps to a job.
            let args: Map<String, Value> = props.keys().filter(|k| schema["required"].as_array().unwrap().iter().any(|r| r == *k)).map(|k| (k.clone(), json!(std::env::temp_dir()))).collect();
            assert!(job(name, &args).is_ok(), "{name}");
        }
        let hint = |n: &str| tools.iter().find(|t| t["name"] == n).unwrap()["annotations"].clone();
        assert_eq!(hint("remove_site")["destructiveHint"], true);
        assert_eq!(hint("stop")["destructiveHint"], true);
        assert_eq!(hint("start")["destructiveHint"], false);
        for ro in ["status", "list_engines", "list_sites", "doctor", "tail_log"] {
            assert_eq!(hint(ro)["readOnlyHint"], true, "{ro}");
        }
    }

    #[test]
    fn redaction() {
        let cases = [
            ("DB_PASSWORD=hunter2", "DB_PASSWORD=[redacted]"),
            ("APP_KEY=base64:abcDEF123+/= next", "APP_KEY=[redacted] next"),
            ("'password' => 'sekret', 'user' => 'bob'", "'password' => '[redacted]', 'user' => 'bob'"),
            (r#"{"password":"p@ss word","ok":1}"#, r#"{"password":"[redacted]","ok":1}"#),
            ("password_confirmation=abc passwords: 3", "password_confirmation=[redacted] passwords: 3"),
            ("Authorization: Bearer eyJhbGciOi.x.y rest", "Authorization: Bearer [redacted] rest"),
            ("connect mysql://root:topsecret@127.0.0.1:3306/app", "connect mysql://root:[redacted]@127.0.0.1:3306/app"),
            ("api_key: AKIA123 and client_secret=s3", "api_key: [redacted] and client_secret=[redacted]"),
            ("Password::hash() failed; TokenMismatchException: CSRF token mismatch", "Password::hash() failed; TokenMismatchException: CSRF token mismatch"),
            ("[2026-12-02 10:00:00] local.ERROR: Undefined variable $user", "[2026-12-02 10:00:00] local.ERROR: Undefined variable $user"),
            ("http://example.test/path?a=1", "http://example.test/path?a=1"),
            ("password=", "password="),
            ("é password=x é", "é password=[redacted] é"),
        ];
        for (line, want) in cases {
            assert_eq!(redact(line), want, "{line}");
        }
    }
}
