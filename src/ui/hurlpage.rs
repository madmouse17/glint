//! API Client page: a friendly form over plain-text Hurl files (https://hurl.dev).
//! Requests live as `.hurl` files in `<project>/.hurl/` or the global Scratch folder.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Color32, FontId, Key, Layout, RichText, ScrollArea, TextEdit, Ui,
};
use serde_json::Value;

use super::config::config_dir;
use super::icons::Icon;
use super::theme::{Glass, Palette};
use super::{action_button, badge, card, card_title, empty_hint, ghost_button, kv, primary_button, segment};

pub struct HurlSite {
    pub host: String,
    pub root: PathBuf,
    pub base_url: String,
}

pub enum HurlAction {
    InstallHurl,
    OpenFile(PathBuf),
    OpenFolder(PathBuf),
}

// ---------------------------------------------------------------- model

const METHODS: [&str; 7] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];
const KINDS: [&str; 4] = ["status", "jsonpath", "header", "body"];
const OPS: [&str; 12] = [
    "==", "!=", ">=", "<=", ">", "<", "contains", "startsWith", "endsWith", "matches", "exists", "not exists",
];
/// Disabled rows are kept in the file as a comment with this marker.
const OFF: &str = "#off ";
const SHOW_LIMIT: usize = 200_000;

#[derive(Clone, Debug, PartialEq)]
struct Row {
    on: bool,
    key: String,
    value: String,
}

impl Row {
    fn new(key: &str, value: &str) -> Self {
        Self { on: true, key: key.into(), value: value.into() }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Assert {
    on: bool,
    kind: &'static str,
    arg: String,
    op: &'static str,
    value: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum BodyKind {
    None,
    Json,
    Form,
    Raw,
}

#[derive(Clone, Debug, PartialEq)]
struct Request {
    method: &'static str,
    url: String,
    query: Vec<Row>,
    headers: Vec<Row>,
    body_kind: BodyKind,
    body: String,
    form: Vec<Row>,
    asserts: Vec<Assert>,
}

impl Request {
    fn new(url: &str) -> Self {
        Self {
            method: "GET",
            url: url.into(),
            query: Vec::new(),
            headers: Vec::new(),
            body_kind: BodyKind::None,
            body: String::new(),
            form: Vec::new(),
            asserts: Vec::new(),
        }
    }
}

fn status_ok() -> Assert {
    Assert { on: true, kind: "status", arg: String::new(), op: "==", value: "200".into() }
}

fn text_op(op: &str) -> bool {
    matches!(op, "contains" | "startsWith" | "endsWith" | "matches")
}

/// Numbers, booleans, null and whole `{{templates}}` are written without quotes.
fn is_lit(s: &str) -> bool {
    (s.starts_with("{{") && s.ends_with("}}") && !s.contains(' '))
        || matches!(serde_json::from_str::<Value>(s), Ok(Value::Number(_) | Value::Bool(_) | Value::Null))
}

fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Reads a `"quoted"` string from the start of `s`; returns it and the rest.
fn read_quoted(s: &str) -> Option<(String, &str)> {
    let mut out = String::new();
    let mut chars = s.strip_prefix('"')?.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => return Some((out, &s[i + 2..])),
            '\\' => match chars.next()?.1 {
                e @ ('"' | '\\') => out.push(e),
                _ => return None,
            },
            c => out.push(c),
        }
    }
    None
}

fn esc(s: &str, key: bool) -> String {
    let s = s.trim().replace('\\', "\\\\").replace('#', "\\#");
    if key { s.replace(':', "\\:") } else { s }
}

fn unesc(s: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = s.trim().chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next()? {
                e @ ('\\' | '#' | ':') => out.push(e),
                _ => return None,
            },
            '#' => return None, // trailing comment: the form would drop it
            c => out.push(c),
        }
    }
    Some(out)
}

fn to_hurl(r: &Request) -> String {
    fn rows(out: &mut String, title: &str, rows: &[Row]) {
        let mut title = title;
        for r in rows.iter().filter(|r| !r.key.trim().is_empty()) {
            out.push_str(title);
            title = "";
            let off = if r.on { "" } else { OFF };
            out.push_str(&format!("{off}{}: {}\n", esc(&r.key, true), esc(&r.value, false)));
        }
    }
    let mut out = format!("{} {}\n", r.method, r.url.trim());
    rows(&mut out, "", &r.headers);
    rows(&mut out, "[Query]\n", &r.query);
    match r.body_kind {
        BodyKind::Form => rows(&mut out, "[Form]\n", &r.form),
        // shortcut: a body containing a ``` line cannot be fenced; switch to Text mode for those.
        BodyKind::Json if !r.body.is_empty() => out.push_str(&format!("```json\n{}\n```\n", r.body)),
        BodyKind::Raw if !r.body.is_empty() => out.push_str(&format!("```\n{}\n```\n", r.body)),
        _ => {}
    }
    if !r.asserts.is_empty() {
        out.push_str("HTTP *\n[Asserts]\n");
        for a in &r.asserts {
            out.push_str(if a.on { "" } else { OFF });
            out.push_str(a.kind);
            if a.kind == "jsonpath" || a.kind == "header" {
                out.push_str(&format!(" {}", quote(a.arg.trim())));
            }
            out.push_str(&format!(" {}", a.op));
            if !a.op.ends_with("exists") {
                let v = a.value.trim();
                let keep = (v.len() >= 2 && v.starts_with('"') && v.ends_with('"')) || (!text_op(a.op) && is_lit(v));
                out.push_str(&format!(" {}", if keep { v.to_string() } else { quote(v) }));
            }
            out.push('\n');
        }
    }
    out
}

fn split_off(t: &str) -> (bool, &str) {
    match t.strip_prefix(OFF) {
        Some(rest) => (false, rest),
        None => (true, t),
    }
}

fn parse_row(t: &str) -> Option<Row> {
    let (on, t) = split_off(t);
    let b = t.as_bytes();
    let colon = (0..b.len()).find(|&i| b[i] == b':' && (i == 0 || b[i - 1] != b'\\'))?;
    Some(Row { on, key: unesc(&t[..colon])?, value: unesc(&t[colon + 1..])? })
}

fn parse_assert(t: &str) -> Option<Assert> {
    let (on, t) = split_off(t);
    let (kind, rest) = t.split_once(' ')?;
    let kind = *KINDS.iter().find(|k| **k == kind)?;
    let (arg, rest) = if kind == "jsonpath" || kind == "header" {
        read_quoted(rest.trim_start())?
    } else {
        (String::new(), rest)
    };
    let rest = rest.trim();
    let op = *OPS.iter().find(|op| rest == **op || rest.starts_with(&format!("{op} ")))?;
    let raw = rest[op.len()..].trim();
    if op.ends_with("exists") != raw.is_empty() {
        return None;
    }
    let value = if raw.starts_with('"') {
        let (inner, tail) = read_quoted(raw)?;
        if !tail.trim().is_empty() {
            return None;
        }
        // "200" must stay quoted, or it would turn into the number 200.
        if !text_op(op) && is_lit(&inner) { raw.to_string() } else { inner }
    } else if raw.is_empty() || (is_lit(raw) && !text_op(op)) {
        raw.to_string()
    } else {
        return None;
    };
    Some(Assert { on, kind, arg, op, value })
}

/// Returns `None` when the file uses anything the form does not model
/// (several requests, captures, options, comments, expected bodies…).
fn parse_hurl(text: &str) -> Option<Request> {
    #[derive(PartialEq)]
    enum S {
        Head,
        Query,
        Form,
        Body,
        Resp,
        Asserts,
    }
    let mut lines = text.lines().peekable();
    let first = lines.find(|l| !l.trim().is_empty())?.trim();
    let (method, url) = first.split_once(' ').unwrap_or((first, ""));
    let mut r = Request::new(unesc(url)?.as_str());
    r.method = *METHODS.iter().find(|m| **m == method)?;
    if r.url.is_empty() {
        return None;
    }
    let mut s = S::Head;
    while let Some(line) = lines.next() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        let request_part = !matches!(s, S::Resp | S::Asserts);
        match t {
            "[Query]" | "[QueryStringParams]" if matches!(s, S::Head | S::Query | S::Form) => s = S::Query,
            "[Form]" | "[FormParams]" if matches!(s, S::Head | S::Query | S::Form) => {
                r.body_kind = BodyKind::Form;
                s = S::Form;
            }
            "[Asserts]" if s == S::Resp => s = S::Asserts,
            _ if request_part && t.starts_with("HTTP") => {
                let code = t[4..].trim();
                if code != "*" {
                    code.parse::<u16>().ok()?;
                    r.asserts.push(Assert { value: code.into(), ..status_ok() });
                }
                s = S::Resp;
            }
            _ if s == S::Asserts => r.asserts.push(parse_assert(t)?),
            _ if s == S::Body || s == S::Resp || (r.body_kind == BodyKind::Form && !t.contains(':')) => return None,
            _ if t.starts_with("```") => {
                if r.body_kind != BodyKind::None {
                    return None;
                }
                r.body_kind = match &t[3..] {
                    "json" => BodyKind::Json,
                    "" => BodyKind::Raw,
                    _ => return None,
                };
                let mut body = Vec::new();
                loop {
                    let l = lines.next()?;
                    if l.trim_end() == "```" {
                        break;
                    }
                    body.push(l);
                }
                r.body = body.join("\n");
                s = S::Body;
            }
            _ if t.starts_with('{') || t.starts_with('[') => {
                if r.body_kind != BodyKind::None {
                    return None;
                }
                let mut body = vec![line];
                while let Some(l) = lines.next_if(|l| !l.trim_start().starts_with("HTTP")) {
                    body.push(l);
                }
                r.body = body.join("\n").trim().to_string();
                serde_json::from_str::<Value>(&r.body).ok()?;
                r.body_kind = BodyKind::Json;
                s = S::Body;
            }
            _ => {
                let row = parse_row(t)?;
                match s {
                    S::Head => r.headers.push(row),
                    S::Query => r.query.push(row),
                    _ => r.form.push(row),
                }
            }
        }
    }
    Some(r)
}

// ---------------------------------------------------------------- files

fn scratch_dir() -> PathBuf {
    config_dir().join("hurl")
}

fn collection_dir(root: &Path) -> PathBuf {
    let public = root.file_name().is_some_and(|n| n.eq_ignore_ascii_case("public"));
    let project = if public { root.parent().unwrap_or(root) } else { root };
    project.join(".hurl")
}

/// Only `.hurl` files directly inside one of our collection folders may be deleted or renamed.
fn is_ours(dir: &Path, file: &Path) -> bool {
    let known = dir.file_name().is_some_and(|n| n == ".hurl") || dir == scratch_dir();
    known && file.parent() == Some(dir) && file.extension().is_some_and(|e| e == "hurl") && file.is_file()
}

fn clean_name(name: &str) -> Option<String> {
    let name = name.trim();
    let name = name.strip_suffix(".hurl").unwrap_or(name);
    let name: String = name
        .chars()
        .map(|c| if c.is_alphanumeric() || "-_ .".contains(c) { c } else { '-' })
        .collect();
    let name = name.trim_matches(|c| c == '.' || c == ' ');
    (!name.is_empty()).then(|| name.to_string())
}

fn unique(dir: &Path, stem: &str) -> PathBuf {
    (1..)
        .map(|n| dir.join(if n == 1 { format!("{stem}.hurl") } else { format!("{stem}-{n}.hurl") }))
        .find(|p| !p.exists())
        .unwrap_or_else(|| dir.join(format!("{stem}.hurl")))
}

fn stem(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

fn parse_vars(text: &str) -> Vec<Row> {
    text.lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| Row::new(k.trim(), v.trim()))
        .collect()
}

fn vars_text(vars: &[Row]) -> String {
    vars.iter()
        .filter(|r| !r.key.trim().is_empty())
        .map(|r| format!("{}={}\n", r.key.trim(), r.value.trim()))
        .collect()
}

fn sensitive(key: &str) -> bool {
    let key = key.to_lowercase();
    ["token", "secret", "password", "key"].iter().any(|w| key.contains(w))
}

// ---------------------------------------------------------------- runner

#[derive(Clone, Debug, Default)]
struct Check {
    ok: bool,
    text: String,
    why: String,
}

#[derive(Clone, Debug, Default)]
struct FileResult {
    path: PathBuf,
    ok: bool,
    ms: u64,
    status: Option<u16>,
    headers: Vec<(String, String)>,
    body: String,
    size: usize,
    checks: Vec<Check>,
    /// Plain-language problem and a hint for what to try.
    error: Option<(String, String)>,
    curl: String,
    raw: String,
}

/// Turns Hurl's assert diagnostic into one plain sentence.
fn plain_failure(message: &str) -> String {
    let grab = |key: &str| {
        message
            .lines()
            .find_map(|l| l.split_once(key))
            .map(|(_, v)| v.trim().replace(['<', '>'], ""))
    };
    match (grab("expected:"), grab("actual:")) {
        (Some(expected), Some(actual)) => format!("expected {expected}, but got {actual}"),
        _ => grab("^ ").unwrap_or_else(|| message.lines().next().unwrap_or("failed").to_string()),
    }
}

fn friendly_error(block: &str) -> (String, String) {
    let title = block.lines().next().unwrap_or("").trim_start_matches("error:").trim();
    let detail = block.lines().find_map(|l| l.split_once("^ ")).map(|(_, d)| d.trim()).unwrap_or("");
    let low = format!("{title} {detail}").to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| low.contains(w));
    let (what, hint) = if has(&["(7)", "could not connect", "refused"]) {
        ("Connection refused: nothing answered at that address.", "Is the stack running? Check the host and port in base_url.")
    } else if has(&["(6)", "resolve host"]) {
        ("Host not found: the name could not be looked up (DNS).", "Check the spelling. Local .test sites need a hosts entry: is the site enabled?")
    } else if has(&["(35)", "(60)", "ssl", "tls", "certificate", "schannel"]) {
        ("Secure connection failed (TLS).", "The server may only speak http://, or its local certificate is not trusted yet.")
    } else if has(&["(28)", "timed out", "timeout"]) {
        ("The server took too long to answer (timeout).", "Is the app stuck or still starting? The limit is 30 seconds.")
    } else if title == "Undefined variable" {
        return (
            format!("A variable has no value: {detail}."),
            "Add it under Variables, or pick a site so base_url is filled in.".into(),
        );
    } else {
        return (format!("{title}: {detail}"), "Open the Raw tab for Hurl's full message.".into());
    };
    (what.into(), hint.into())
}

/// Builds one file's result from Hurl's `--report-json` output plus its stderr.
fn parse_result(file: &Path, report: &Value, report_dir: &Path, stderr: &str, alone: bool) -> FileResult {
    let name = file.display().to_string();
    let source = fs::read_to_string(file).unwrap_or_default();
    let lines: Vec<&str> = source.lines().collect();
    let mut r = FileResult { path: file.to_path_buf(), ..Default::default() };
    let entry = report.as_array().and_then(|a| a.iter().find(|f| f["filename"].as_str() == Some(&name)));
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let mut last_line = 0;
    if let Some(f) = entry {
        r.ok = f["success"].as_bool().unwrap_or(false);
        r.ms = f["time"].as_u64().unwrap_or(0);
        for e in list(&f["entries"]) {
            if let Some(curl) = e["curl_cmd"].as_str() {
                r.curl.push_str(curl);
                r.curl.push('\n');
            }
            for a in list(&e["asserts"]) {
                let line = a["line"].as_u64().unwrap_or(0) as usize;
                let ok = a["success"].as_bool().unwrap_or(false);
                let why = a["message"].as_str().map(plain_failure).unwrap_or_default();
                let text = lines.get(line.wrapping_sub(1)).map(|l| l.trim()).unwrap_or("").to_string();
                if line == last_line {
                    // `HTTP 200` yields a version and a status assert on one line.
                    if let (false, Some(prev)) = (ok, r.checks.last_mut()) {
                        prev.ok = false;
                        prev.why = why;
                    }
                } else if text != "HTTP *" {
                    r.checks.push(Check { ok, text, why });
                }
                last_line = line;
            }
            if let Some(call) = list(&e["calls"]).last() {
                let resp = &call["response"];
                r.status = resp["status"].as_u64().map(|s| s as u16);
                r.headers = list(&resp["headers"])
                    .iter()
                    .map(|h| (h["name"].as_str().unwrap_or("").to_string(), h["value"].as_str().unwrap_or("").to_string()))
                    .collect();
                let bytes = resp["body"].as_str().and_then(|b| fs::read(report_dir.join(b)).ok()).unwrap_or_default();
                r.size = bytes.len();
                r.body = String::from_utf8_lossy(&bytes).into_owned();
            }
        }
    }
    let mut blocks: Vec<String> = Vec::new();
    for line in stderr.lines() {
        match blocks.last_mut() {
            Some(block) if !line.starts_with("error:") => {
                block.push('\n');
                block.push_str(line);
            }
            _ => blocks.push(line.to_string()),
        }
    }
    blocks.retain(|b| alone || b.contains(&name));
    r.error = blocks.iter().find(|b| b.starts_with("error:") && !b.starts_with("error: Assert")).map(|b| friendly_error(b));
    if entry.is_none() && r.error.is_none() {
        r.error = Some(("Hurl gave no result for this file.".into(), "Open the Raw tab for details.".into()));
    }
    r.raw = blocks.join("\n");
    if let Some(f) = entry {
        r.raw.push_str("\n\n");
        r.raw.push_str(&serde_json::to_string_pretty(f).unwrap_or_default());
    }
    r
}

/// Runs Hurl once over `files`. `--report-json` is the only output that carries status, headers,
/// timings, assert results, the curl command and (in its store folder) the response body.
fn run_hurl(exe: &Path, files: &[PathBuf], base_url: &str, vars: Option<&Path>, cancel: &AtomicBool) -> Result<Vec<FileResult>, String> {
    static RUN: AtomicUsize = AtomicUsize::new(0);
    let n = RUN.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("glint-hurl-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).map_err(|e| format!("Could not create a temp folder: {e}"))?;
    let stderr_path = dir.join("stderr.txt");
    let stderr = fs::File::create(&stderr_path).map_err(|e| format!("Could not create a temp file: {e}"))?;
    let mut cmd = Command::new(exe);
    cmd.args(files)
        .arg("--report-json")
        .arg(dir.join("report"))
        .args(["--no-output", "--no-color", "--max-time", "30", "--connect-timeout", "10"]);
    if !base_url.is_empty() {
        cmd.arg("--variable").arg(format!("base_url={base_url}"));
    }
    if let Some(vars) = vars {
        cmd.arg("--variables-file").arg(vars);
    }
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(stderr);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd.spawn().map_err(|e| format!("Could not start Hurl: {e}"))?;
    let deadline = Instant::now() + Duration::from_secs(40 * files.len().max(1) as u64);
    let stopped = loop {
        match child.try_wait() {
            Ok(Some(_)) => break None,
            Ok(None) => {}
            Err(e) => break Some(format!("Lost track of Hurl: {e}")),
        }
        if cancel.load(Ordering::Relaxed) {
            break Some(String::from("Cancelled. Nothing was changed."));
        }
        if Instant::now() > deadline {
            break Some(String::from("Stopped: Hurl ran past the time limit."));
        }
        std::thread::sleep(Duration::from_millis(40));
    };
    if let Some(why) = stopped {
        let _ = child.kill();
        let _ = child.wait();
        let _ = fs::remove_dir_all(&dir);
        return Err(why);
    }
    let stderr = String::from_utf8_lossy(&fs::read(&stderr_path).unwrap_or_default()).into_owned();
    let report_dir = dir.join("report");
    let report = fs::read_to_string(report_dir.join("report.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    let out = files.iter().map(|f| parse_result(f, &report, &report_dir, &stderr, files.len() == 1)).collect();
    let _ = fs::remove_dir_all(&dir);
    Ok(out)
}

// ---------------------------------------------------------------- page

struct Doc {
    path: PathBuf,
    req: Request,
    text: String,
    text_mode: bool,
    /// The file is beyond what the form models; stay in Text mode.
    complex: bool,
    saved: String,
}

impl Doc {
    fn current(&self) -> String {
        if self.text_mode { self.text.clone() } else { to_hurl(&self.req) }
    }
}

enum Pending {
    Rename(String),
    Delete,
}

struct Job {
    rx: Receiver<Result<Vec<FileResult>, String>>,
    cancel: Arc<AtomicBool>,
    started: Instant,
}

struct Past {
    status: Option<u16>,
    ok: bool,
    ms: u64,
}

impl Past {
    fn label(&self) -> String {
        let verdict = if self.ok { "ok" } else { "failed" };
        match self.status {
            Some(code) => format!("{code} {verdict}"),
            None => String::from("no response"),
        }
    }
}

type Collection = (String, PathBuf, String);

pub struct HurlPage {
    dir: PathBuf,
    base_url: String,
    files: Vec<PathBuf>,
    scanned: Instant,
    search: String,
    doc: Option<Doc>,
    pending: Option<Pending>,
    vars: Vec<Row>,
    vars_saved: String,
    reveal: bool,
    tab: usize,
    rtab: usize,
    job: Option<Job>,
    results: Vec<FileResult>,
    run_error: Option<String>,
    history: HashMap<PathBuf, Vec<Past>>,
    note: String,
}

impl HurlPage {
    pub fn new() -> Self {
        Self {
            dir: PathBuf::new(),
            base_url: String::new(),
            files: Vec::new(),
            scanned: Instant::now(),
            search: String::new(),
            doc: None,
            pending: None,
            vars: Vec::new(),
            vars_saved: String::new(),
            reveal: false,
            tab: 0,
            rtab: 0,
            job: None,
            results: Vec::new(),
            run_error: None,
            history: HashMap::new(),
            note: String::new(),
        }
    }

    pub fn tick(&mut self, ctx: &egui::Context) {
        let Some(job) = &self.job else { return };
        match job.rx.try_recv() {
            Ok(Ok(results)) => {
                for r in &results {
                    let past = self.history.entry(r.path.clone()).or_default();
                    past.push(Past { status: r.status, ok: r.ok, ms: r.ms });
                    if past.len() > 10 {
                        past.remove(0);
                    }
                }
                // Land on the tab that explains the outcome.
                let failed = results.len() == 1 && results[0].checks.iter().any(|c| !c.ok);
                self.rtab = if failed { 2 } else { 0 };
                self.results = results;
                self.run_error = None;
                self.job = None;
            }
            Ok(Err(e)) => {
                self.run_error = Some(e);
                self.job = None;
            }
            Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(100)),
            Err(TryRecvError::Disconnected) => {
                self.run_error = Some(String::from("The Hurl worker stopped unexpectedly."));
                self.job = None;
            }
        }
    }

    pub fn show(&mut self, ui: &mut Ui, p: &Palette, hurl_exe: Option<&Path>, sites: &[HurlSite]) -> Option<HurlAction> {
        let mut action = None;
        let Some(exe) = hurl_exe else {
            card(ui, p, |ui| {
                ui.set_width(ui.available_width());
                card_title(ui, "API Client", "Try your endpoints without leaving glint", p);
                ui.add_space(10.0);
                empty_hint(
                    ui,
                    Icon::Send,
                    "Hurl is not installed yet",
                    "Hurl runs HTTP requests written as plain text files, so your API calls live next to your code and work with git.",
                    p,
                );
                ui.add_space(10.0);
                if primary_button(ui, "Install Hurl", Icon::Download, p).clicked() {
                    action = Some(HurlAction::InstallHurl);
                }
            });
            return action;
        };

        let mut cols: Vec<Collection> = vec![(String::from("Scratch (no site)"), scratch_dir(), String::new())];
        cols.extend(sites.iter().map(|s| (s.host.clone(), collection_dir(&s.root), s.base_url.clone())));
        match cols.iter().find(|c| c.1 == self.dir) {
            Some(c) => self.base_url = c.2.clone(),
            None => self.select(cols.get(1).unwrap_or(&cols[0])),
        }
        if self.scanned.elapsed() > Duration::from_secs(2) {
            self.rescan();
        }
        let hotkey = ui.ctx().input(|i| i.modifiers.command && i.key_pressed(Key::Enter));
        let mut run = None;
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(250.0);
                self.sidebar(ui, p, &cols, &mut action, &mut run);
            });
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                self.editor(ui, p, &mut action, &mut run);
                ui.add_space(12.0);
                self.response(ui, p);
            });
        });
        self.flush();
        if hotkey && self.doc.is_some() {
            run = Some(false);
        }
        if let Some(all) = run {
            self.start(exe, all);
        }
        action
    }

    fn select(&mut self, c: &Collection) {
        self.dir = c.1.clone();
        self.base_url = c.2.clone();
        self.doc = None;
        self.pending = None;
        self.note.clear();
        self.vars = parse_vars(&fs::read_to_string(self.dir.join("vars.env")).unwrap_or_default());
        self.vars_saved = vars_text(&self.vars);
        self.rescan();
        if let Some(first) = self.files.first().cloned() {
            self.open(first);
        }
    }

    fn rescan(&mut self) {
        self.scanned = Instant::now();
        self.files = fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|f| f.extension().is_some_and(|e| e == "hurl") && f.is_file())
            .collect();
        self.files.sort();
    }

    fn open(&mut self, path: PathBuf) {
        let text = fs::read_to_string(&path).unwrap_or_default();
        let parsed = parse_hurl(&text);
        let complex = parsed.is_none();
        let req = parsed.unwrap_or_else(|| Request::new(""));
        // `saved` is the form's own rendering, so merely opening a file never rewrites it.
        let saved = if complex { text.clone() } else { to_hurl(&req) };
        self.doc = Some(Doc { path, req, text, text_mode: complex, complex, saved });
        self.pending = None;
    }

    /// Autosave: writes the open request and vars.env whenever they differ from disk.
    fn flush(&mut self) {
        let mut write = |path: &Path, text: &str| {
            let done = fs::create_dir_all(&self.dir).and_then(|_| fs::write(path, text));
            if let Err(e) = done {
                self.note = format!("Could not save {}: {e}", path.display());
            }
        };
        if let Some(doc) = &mut self.doc {
            let now = doc.current();
            if now != doc.saved {
                write(&doc.path, &now);
                doc.saved = now;
            }
        }
        let now = vars_text(&self.vars);
        if now != self.vars_saved {
            write(&self.dir.join("vars.env"), &now);
            self.vars_saved = now;
        }
    }

    fn start(&mut self, exe: &Path, all: bool) {
        if self.job.is_some() {
            return;
        }
        self.flush();
        let files = match (&self.doc, all) {
            (_, true) => self.files.clone(),
            (Some(doc), false) => vec![doc.path.clone()],
            (None, false) => Vec::new(),
        };
        if files.is_empty() {
            return;
        }
        let has_vars = self.vars.iter().any(|r| !r.key.trim().is_empty());
        let vars = has_vars.then(|| self.dir.join("vars.env"));
        // A base_url in vars.env wins; passing both makes Hurl refuse to run.
        let own_base = self.vars.iter().any(|r| r.key.trim() == "base_url");
        let base_url = if own_base { String::new() } else { self.base_url.clone() };
        let exe = exe.to_path_buf();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(run_hurl(&exe, &files, &base_url, vars.as_deref(), &flag));
        });
        self.job = Some(Job { rx, cancel, started: Instant::now() });
        self.run_error = None;
    }

    fn sidebar(&mut self, ui: &mut Ui, p: &Palette, cols: &[Collection], action: &mut Option<HurlAction>, run: &mut Option<bool>) {
        card(ui, p, |ui| {
            ui.set_width(ui.available_width());
            card_title(ui, "Requests", "Plain .hurl files, friendly to git", p);
            ui.add_space(8.0);
            ui.label(RichText::new("Site").color(p.muted).size(10.5));
            let current = cols.iter().find(|c| c.1 == self.dir).map(|c| c.0.as_str()).unwrap_or("");
            let mut pick = None;
            egui::ComboBox::from_id_salt("glint-hurl-site")
                .selected_text(current)
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    for c in cols {
                        if ui.selectable_label(c.1 == self.dir, &c.0).clicked() {
                            pick = Some(c);
                        }
                    }
                });
            if let Some(c) = pick {
                self.flush();
                self.select(c);
            }
            ui.add(TextEdit::singleline(&mut self.search).hint_text("Search requests").desired_width(f32::INFINITY));

            let needle = self.search.to_lowercase();
            let mut open = None;
            ScrollArea::vertical().id_salt("glint-hurl-files").max_height(280.0).show(ui, |ui| {
                ui.with_layout(Layout::top_down_justified(Align::Min), |ui| {
                    for f in &self.files {
                        let name = stem(f);
                        if !name.to_lowercase().contains(&needle) {
                            continue;
                        }
                        let label = match self.history.get(f).and_then(|h| h.last()) {
                            Some(last) => format!("{name}  ·  {}", last.label()),
                            None => name,
                        };
                        let selected = self.doc.as_ref().is_some_and(|d| d.path == *f);
                        if ui.selectable_label(selected, label).clicked() {
                            open = Some(f.clone());
                        }
                    }
                });
            });
            if self.files.is_empty() {
                empty_hint(ui, Icon::FileText, "No requests yet", "Press New to write the first one.", p);
            }
            if let Some(f) = open {
                self.flush();
                self.open(f);
            }

            ui.add_space(6.0);
            let current = self.doc.as_ref().map(|d| d.path.clone());
            let has = current.is_some();
            ui.horizontal_wrapped(|ui| {
                if primary_button(ui, "New", Icon::Plus, p).clicked() {
                    self.flush();
                    let url = if self.base_url.is_empty() { "http://localhost/" } else { "{{base_url}}/" };
                    let mut req = Request::new(url);
                    req.asserts.push(status_ok());
                    self.create("new-request", &to_hurl(&req));
                }
                if action_button(ui, "Duplicate", Icon::Copy, false, p, has).clicked() {
                    self.flush();
                    if let Some(doc) = &self.doc {
                        let (name, text) = (format!("{}-copy", stem(&doc.path)), doc.saved.clone());
                        self.create(&name, &text);
                    }
                }
                if action_button(ui, "Rename", Icon::FileText, false, p, has).clicked() {
                    self.pending = current.as_deref().map(|f| Pending::Rename(stem(f)));
                }
                if action_button(ui, "Delete", Icon::Trash, false, p, has).clicked() {
                    self.pending = Some(Pending::Delete);
                }
            });
            if let Some(file) = current {
                self.confirm(ui, p, &file);
            }
            if !self.note.is_empty() {
                ui.label(RichText::new(&self.note).color(p.danger).size(11.0));
            }
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if action_button(ui, "Run all", Icon::Play, false, p, !self.files.is_empty()).clicked() {
                    *run = Some(true);
                }
                if ghost_button(ui, "Open folder", Icon::Folder, p).clicked() {
                    let _ = fs::create_dir_all(&self.dir);
                    *action = Some(HurlAction::OpenFolder(self.dir.clone()));
                }
            });
        });
    }

    /// Inline rename field / delete confirmation for the open file.
    fn confirm(&mut self, ui: &mut Ui, p: &Palette, file: &Path) {
        let mut done = false;
        match &mut self.pending {
            None => return,
            Some(Pending::Rename(name)) => {
                ui.label(RichText::new("New name").color(p.muted).size(10.5));
                let field = ui.add(TextEdit::singleline(name).desired_width(f32::INFINITY));
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                let save = ui.horizontal(|ui| {
                    let save = primary_button(ui, "Save name", Icon::Check, p).clicked();
                    done = ghost_button(ui, "Cancel", Icon::Close, p).clicked();
                    save
                });
                if save.inner || enter {
                    let target = clean_name(name).map(|n| self.dir.join(format!("{n}.hurl")));
                    self.note = match target {
                        _ if !is_ours(&self.dir, file) => String::from("That file is outside this collection."),
                        None => String::from("Please type a name."),
                        Some(t) if t == file => String::new(),
                        Some(t) if t.exists() => String::from("A request with that name already exists."),
                        Some(t) => match fs::rename(file, &t) {
                            Ok(()) => {
                                if let Some(past) = self.history.remove(file) {
                                    self.history.insert(t.clone(), past);
                                }
                                if let Some(doc) = &mut self.doc {
                                    doc.path = t;
                                }
                                String::new()
                            }
                            Err(e) => format!("Could not rename: {e}"),
                        },
                    };
                    done = self.note.is_empty();
                }
            }
            Some(Pending::Delete) => {
                let name = file.file_name().unwrap_or_default().to_string_lossy();
                ui.label(RichText::new(format!("Delete {name}? This cannot be undone.")).color(p.text).size(11.5));
                ui.horizontal(|ui| {
                    if ghost_button(ui, "Yes, delete", Icon::Trash, p).clicked() {
                        self.note = match is_ours(&self.dir, file).then(|| fs::remove_file(file)) {
                            None => String::from("That file is outside this collection, so it was left alone."),
                            Some(Err(e)) => format!("Could not delete: {e}"),
                            Some(Ok(())) => String::new(),
                        };
                        if self.note.is_empty() {
                            self.doc = None;
                        }
                        done = true;
                    }
                    done |= primary_button(ui, "Keep it", Icon::Close, p).clicked();
                });
            }
        }
        if done {
            self.pending = None;
            self.rescan();
        }
    }

    fn create(&mut self, name: &str, text: &str) {
        let path = unique(&self.dir, name);
        match fs::create_dir_all(&self.dir).and_then(|_| fs::write(&path, text)) {
            Ok(()) => {
                self.note.clear();
                self.rescan();
                self.open(path.clone());
                self.pending = Some(Pending::Rename(stem(&path)));
            }
            Err(e) => self.note = format!("Could not create the file: {e}"),
        }
    }

    fn editor(&mut self, ui: &mut Ui, p: &Palette, action: &mut Option<HurlAction>, run: &mut Option<bool>) {
        let Self { doc, vars, reveal, tab, results, base_url, job, .. } = self;
        let busy = job.is_some();
        card(ui, p, |ui| {
            ui.set_width(ui.available_width());
            let Some(doc) = doc else {
                card_title(ui, "API Client", "Requests are saved automatically as you type", p);
                ui.add_space(8.0);
                empty_hint(ui, Icon::Send, "No request open", "Pick one on the left, or press New.", p);
                return;
            };
            ui.horizontal(|ui| {
                let name = doc.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                ui.label(RichText::new(name).color(p.text).font(super::theme::bold(14.5)));
                ui.add_space(6.0);
                if segment(ui, "Form", Icon::Layers, !doc.text_mode, p).clicked() && doc.text_mode {
                    match parse_hurl(&doc.text) {
                        Some(req) => {
                            doc.req = req;
                            doc.text_mode = false;
                            doc.complex = false;
                        }
                        None => doc.complex = true,
                    }
                }
                if segment(ui, "Text", Icon::Code, doc.text_mode, p).clicked() && !doc.text_mode {
                    doc.text = to_hurl(&doc.req);
                    doc.text_mode = true;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ghost_button(ui, "Open in editor", Icon::External, p).clicked() {
                        *action = Some(HurlAction::OpenFile(doc.path.clone()));
                    }
                    let curl = results.iter().find(|r| r.path == doc.path).map(|r| r.curl.trim()).unwrap_or("");
                    let copy = action_button(ui, "Copy as curl", Icon::Copy, false, p, !curl.is_empty())
                        .on_hover_text("Send the request once, then copy the exact curl command Hurl ran.");
                    if copy.clicked() {
                        ui.ctx().copy_text(curl.to_string());
                    }
                });
            });
            if doc.complex {
                ui.label(
                    RichText::new("This file uses Hurl features the form cannot show (several requests, captures, options or comments), so it stays in Text mode. Nothing was changed.")
                        .color(p.muted)
                        .size(11.0),
                );
            }
            ui.add_space(8.0);
            let send = |ui: &mut Ui| {
                let label = if busy { "Running…" } else { "Send" };
                action_button(ui, label, Icon::Send, true, p, !busy).on_hover_text("Ctrl + Enter").clicked()
            };
            if doc.text_mode {
                ui.add(
                    TextEdit::multiline(&mut doc.text)
                        .code_editor()
                        .desired_rows(12)
                        .desired_width(f32::INFINITY),
                );
                if send(ui) {
                    *run = Some(false);
                }
            } else {
                let req = &mut doc.req;
                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt("glint-hurl-method").selected_text(req.method).width(92.0).show_ui(ui, |ui| {
                        for m in METHODS {
                            ui.selectable_value(&mut req.method, m, m);
                        }
                    });
                    ui.add(
                        TextEdit::singleline(&mut req.url)
                            .hint_text("{{base_url}}/api/health")
                            .desired_width((ui.available_width() - 90.0).max(80.0))
                            .font(FontId::monospace(12.0)),
                    );
                    if send(ui) {
                        *run = Some(false);
                    }
                });
                ui.add_space(8.0);
                let count = |rows: &[Row]| rows.iter().filter(|r| r.on && !r.key.trim().is_empty()).count();
                let tabs = [
                    (format!("Params ({})", count(&req.query)), Icon::Search),
                    (format!("Headers ({})", count(&req.headers)), Icon::FileText),
                    (String::from("Body"), Icon::Code),
                    (format!("Asserts ({})", req.asserts.iter().filter(|a| a.on).count()), Icon::Check),
                ];
                ui.horizontal_wrapped(|ui| {
                    for (i, (label, icon)) in tabs.iter().enumerate() {
                        if segment(ui, label, *icon, *tab == i, p).clicked() {
                            *tab = i;
                        }
                    }
                });
                ui.add_space(6.0);
                match *tab {
                    0 => rows_editor(ui, p, "q", &mut req.query, ("name", "value"), None),
                    1 => rows_editor(ui, p, "h", &mut req.headers, ("Header-Name", "value"), None),
                    2 => body_editor(ui, p, req),
                    _ => asserts_editor(ui, p, &mut req.asserts),
                }
            }
            ui.add_space(8.0);
            let named = vars.iter().filter(|r| !r.key.trim().is_empty()).count();
            egui::CollapsingHeader::new(RichText::new(format!("Variables ({})", named + 1)).color(p.muted).size(11.5))
                .id_salt("glint-hurl-vars")
                .show(ui, |ui| {
                    let base = if base_url.is_empty() { "not set (Scratch has no site)" } else { base_url.as_str() };
                    ui.label(RichText::new(format!("base_url = {base}   (filled in from the site)")).color(p.muted).size(11.0));
                    rows_editor(ui, p, "v", vars, ("NAME", "value"), Some(*reveal));
                    ui.horizontal(|ui| {
                        let (label, icon) = if *reveal { ("Hide secrets", Icon::EyeOff) } else { ("Show secrets", Icon::Eye) };
                        if ghost_button(ui, label, icon, p).clicked() {
                            *reveal = !*reveal;
                        }
                        ui.label(
                            RichText::new("Use as {{NAME}}. Saved in vars.env next to the requests: keep it out of git if it holds secrets.")
                                .color(p.faint)
                                .size(10.5),
                        );
                    });
                });
        });
    }

    fn response(&mut self, ui: &mut Ui, p: &Palette) {
        if let Some(job) = &self.job {
            card(ui, p, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spinner();
                    let secs = job.started.elapsed().as_secs_f32();
                    ui.label(RichText::new(format!("Running… {secs:.1} s")).color(p.text).size(13.0));
                    if ghost_button(ui, "Cancel", Icon::Close, p).clicked() {
                        job.cancel.store(true, Ordering::Relaxed);
                    }
                });
            });
            return;
        }
        if let Some(error) = &self.run_error {
            card(ui, p, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("The run did not finish").color(p.danger).font(super::theme::bold(13.0)));
                ui.label(RichText::new(error).color(p.muted).size(11.5));
            });
            ui.add_space(12.0);
        }
        if self.results.len() > 1 {
            let mut open = None;
            card(ui, p, |ui| {
                ui.set_width(ui.available_width());
                let passed = self.results.iter().filter(|r| r.ok).count();
                let failed = self.results.len() - passed;
                let verdict = if failed == 0 { "everything passed" } else { "some need a look" };
                card_title(ui, &format!("Run all: {passed} passed, {failed} failed"), verdict, p);
                ui.add_space(6.0);
                for r in &self.results {
                    let status = r.status.map(|s| s.to_string()).unwrap_or_else(|| String::from("no response"));
                    ui.horizontal(|ui| {
                        pass_badge(ui, r.ok, p);
                        if ui.link(stem(&r.path)).clicked() {
                            open = Some(r.path.clone());
                        }
                        ui.label(RichText::new(format!("{status}  ·  {} ms", r.ms)).color(p.muted).size(11.0));
                    });
                }
            });
            ui.add_space(12.0);
            if let Some(path) = open {
                self.flush();
                self.open(path);
            }
        }
        let Some(doc) = &self.doc else { return };
        let Some(r) = self.results.iter().find(|r| r.path == doc.path) else {
            if self.run_error.is_none() {
                card(ui, p, |ui| {
                    ui.set_width(ui.available_width());
                    empty_hint(ui, Icon::Send, "No response yet", "Press Send or Ctrl + Enter. The answer shows up here.", p);
                });
            }
            return;
        };
        let rtab = &mut self.rtab;
        let history = self.history.get(&r.path);
        card(ui, p, |ui| {
            ui.set_width(ui.available_width());
            let failed = r.checks.iter().filter(|c| !c.ok).count();
            ui.horizontal(|ui| {
                let (text, fill) = match r.status {
                    Some(code) => (format!("{code} {}", status_words(code)), status_fill(code, p)),
                    None => (String::from("No response"), p.danger_fill),
                };
                badge(ui, &text, fill, p);
                ui.spacing_mut().item_spacing.x = 18.0;
                kv(ui, "Time", &format!("{} ms", r.ms), p);
                kv(ui, "Size", &size_text(r.size), p);
                let checks = match (r.checks.len(), failed) {
                    (0, _) => String::from("none"),
                    (n, 0) => format!("all {n} passed"),
                    (n, f) => format!("{f} of {n} failed"),
                };
                kv(ui, "Asserts", &checks, p);
            });
            if let Some((what, hint)) = &r.error {
                ui.add_space(6.0);
                p.banner(p.danger_fill).show_glass(ui, p, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(what).color(p.text).font(super::theme::bold(12.5)));
                    ui.label(RichText::new(format!("Try this: {hint}")).color(p.muted).size(11.5));
                });
            }
            if let Some(past) = history.filter(|h| h.len() > 1) {
                let runs: Vec<String> = past.iter().rev().map(|h| format!("{} {} ms", h.label(), h.ms)).collect();
                ui.add(egui::Label::new(RichText::new(format!("Recent runs: {}", runs.join("   |   "))).color(p.faint).size(10.5)).truncate());
            }
            ui.add_space(8.0);
            let pretty = serde_json::from_str::<Value>(&r.body).ok().and_then(|v| serde_json::to_string_pretty(&v).ok());
            let body = pretty.as_deref().unwrap_or(&r.body);
            let headers: String = r.headers.iter().map(|(k, v)| format!("{k}: {v}\n")).collect();
            let tabs = [
                (String::from("Body"), Icon::Code),
                (format!("Headers ({})", r.headers.len()), Icon::FileText),
                (format!("Asserts ({}/{})", r.checks.len() - failed, r.checks.len()), Icon::Check),
                (String::from("Raw"), Icon::Terminal),
            ];
            ui.horizontal_wrapped(|ui| {
                for (i, (label, icon)) in tabs.iter().enumerate() {
                    if segment(ui, label, *icon, *rtab == i, p).clicked() {
                        *rtab = i;
                    }
                }
                let copy = match *rtab {
                    0 => Some(body),
                    1 => Some(headers.as_str()),
                    3 => Some(r.raw.as_str()),
                    _ => None,
                };
                if let Some(text) = copy {
                    if ghost_button(ui, "Copy", Icon::Copy, p).clicked() {
                        ui.ctx().copy_text(text.to_string());
                    }
                }
            });
            ui.add_space(6.0);
            ScrollArea::vertical().id_salt("glint-hurl-response").max_height(360.0).auto_shrink([false, true]).show(ui, |ui| match *rtab {
                0 if body.is_empty() => {
                    ui.label(RichText::new("(empty body)").color(p.faint).size(11.5));
                }
                0 => mono(ui, body, p.text),
                1 => mono(ui, &headers, p.text),
                2 => {
                    if r.checks.is_empty() {
                        ui.label(RichText::new("This request has no asserts. Add some in the Asserts tab to check the answer automatically.").color(p.faint).size(11.5));
                    }
                    for c in &r.checks {
                        ui.horizontal_wrapped(|ui| {
                            pass_badge(ui, c.ok, p);
                            ui.label(RichText::new(&c.text).color(p.text).font(FontId::monospace(11.5)));
                        });
                        if !c.ok {
                            ui.label(RichText::new(format!("        {}", c.why)).color(p.muted).size(11.5));
                        }
                    }
                }
                _ => mono(ui, &r.raw, p.muted),
            });
        });
    }
}

// ---------------------------------------------------------------- widgets

fn mono(ui: &mut Ui, text: &str, color: Color32) {
    let shown: String = text.chars().take(SHOW_LIMIT).collect();
    ui.add(egui::Label::new(RichText::new(shown).color(color).font(FontId::monospace(11.5))).selectable(true));
    if text.len() > SHOW_LIMIT {
        ui.label(RichText::new("… cut off here. Copy still copies everything.").color(color).size(10.5));
    }
}

fn status_fill(code: u16, p: &Palette) -> Color32 {
    match code {
        200..=299 => p.success_fill,
        300..=399 => p.accent,
        400..=499 => p.warning_fill,
        _ => p.danger_fill,
    }
}

fn pass_badge(ui: &mut Ui, ok: bool, p: &Palette) {
    if ok {
        badge(ui, "Pass", p.success_fill, p);
    } else {
        badge(ui, "Fail", p.danger_fill, p);
    }
}

fn status_words(code: u16) -> &'static str {
    match code {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        301 => "Moved Permanently",
        302 => "Found",
        304 => "Not Modified",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        419 => "Page Expired",
        422 => "Unprocessable",
        429 => "Too Many Requests",
        500 => "Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        200..=299 => "Success",
        300..=399 => "Redirect",
        400..=499 => "Client error",
        _ => "Server error",
    }
}

fn size_text(bytes: usize) -> String {
    if bytes < 1024 { format!("{bytes} B") } else { format!("{:.1} KB", bytes as f64 / 1024.0) }
}

/// Key/value rows. `secret` is `Some(reveal)` for variables: no enable box, sensitive values masked.
fn rows_editor(ui: &mut Ui, p: &Palette, id: &str, rows: &mut Vec<Row>, hints: (&str, &str), secret: Option<bool>) {
    let mut remove = None;
    let width = (ui.available_width() - 130.0).max(120.0);
    for (i, row) in rows.iter_mut().enumerate() {
        ui.push_id((id, i), |ui| {
            ui.horizontal(|ui| {
                if secret.is_none() {
                    ui.checkbox(&mut row.on, "").on_hover_text("Send this row");
                }
                ui.add(TextEdit::singleline(&mut row.key).hint_text(hints.0).desired_width(width * 0.36));
                let mask = secret == Some(false) && sensitive(&row.key);
                ui.add(TextEdit::singleline(&mut row.value).hint_text(hints.1).password(mask).desired_width(width * 0.64));
                if ghost_button(ui, "Remove", Icon::Trash, p).clicked() {
                    remove = Some(i);
                }
            });
        });
    }
    if let Some(i) = remove {
        rows.remove(i);
    }
    if ghost_button(ui, "Add row", Icon::Plus, p).clicked() {
        rows.push(Row::new("", ""));
    }
}

fn body_editor(ui: &mut Ui, p: &Palette, req: &mut Request) {
    ui.horizontal(|ui| {
        let kinds = [(BodyKind::None, "None"), (BodyKind::Json, "JSON"), (BodyKind::Form, "Form"), (BodyKind::Raw, "Raw")];
        for (kind, label) in kinds {
            if segment(ui, label, Icon::Code, req.body_kind == kind, p).clicked() {
                req.body_kind = kind;
            }
        }
    });
    ui.add_space(4.0);
    match req.body_kind {
        BodyKind::None => {
            ui.label(RichText::new("This request sends no body.").color(p.faint).size(11.5));
        }
        BodyKind::Form => rows_editor(ui, p, "f", &mut req.form, ("field", "value"), None),
        kind => {
            let hint = if kind == BodyKind::Json { "{\n  \"name\": \"value\"\n}" } else { "Anything you like" };
            ui.add(
                TextEdit::multiline(&mut req.body)
                    .hint_text(hint)
                    .code_editor()
                    .desired_rows(7)
                    .desired_width(f32::INFINITY),
            );
            if kind != BodyKind::Json {
                return;
            }
            let parsed = serde_json::from_str::<Value>(&req.body);
            ui.horizontal_wrapped(|ui| {
                if action_button(ui, "Format", Icon::Wrench, false, p, parsed.is_ok()).clicked() {
                    if let Ok(value) = &parsed {
                        req.body = serde_json::to_string_pretty(value).unwrap_or_default();
                    }
                }
                match &parsed {
                    _ if req.body.trim().is_empty() => {}
                    Ok(_) => {
                        ui.label(RichText::new("Valid JSON. Sent as application/json.").color(p.success).size(11.0));
                    }
                    Err(e) => {
                        let tip = if req.body.contains("{{") { " (fine if that is a {{variable}} outside quotes)" } else { "" };
                        ui.label(RichText::new(format!("Not valid JSON yet: {e}{tip}")).color(p.warning).size(11.0));
                    }
                }
            });
        }
    }
}

fn asserts_editor(ui: &mut Ui, p: &Palette, asserts: &mut Vec<Assert>) {
    let mut remove = None;
    for (i, a) in asserts.iter_mut().enumerate() {
        ui.push_id(("a", i), |ui| {
            ui.horizontal(|ui| {
                ui.checkbox(&mut a.on, "").on_hover_text("Check this");
                egui::ComboBox::from_id_salt("kind").selected_text(a.kind).width(86.0).show_ui(ui, |ui| {
                    for k in KINDS {
                        ui.selectable_value(&mut a.kind, k, k);
                    }
                });
                if a.kind == "jsonpath" || a.kind == "header" {
                    let hint = if a.kind == "jsonpath" { "$.data.id" } else { "Content-Type" };
                    ui.add(TextEdit::singleline(&mut a.arg).hint_text(hint).desired_width(150.0));
                }
                egui::ComboBox::from_id_salt("op").selected_text(a.op).width(96.0).show_ui(ui, |ui| {
                    for op in OPS {
                        ui.selectable_value(&mut a.op, op, op);
                    }
                });
                if !a.op.ends_with("exists") {
                    ui.add(TextEdit::singleline(&mut a.value).hint_text("expected").desired_width(150.0));
                }
                if ghost_button(ui, "Remove", Icon::Trash, p).clicked() {
                    remove = Some(i);
                }
            });
        });
    }
    if let Some(i) = remove {
        asserts.remove(i);
    }
    ui.horizontal_wrapped(|ui| {
        if ghost_button(ui, "Add assert", Icon::Plus, p).clicked() {
            asserts.push(Assert { kind: "jsonpath", arg: String::new(), value: String::new(), ..status_ok() });
        }
        if ghost_button(ui, "Expect status 200", Icon::Check, p).clicked() {
            asserts.push(status_ok());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Request {
        Request {
            method: "POST",
            url: "{{base_url}}/api/items".into(),
            query: vec![Row::new("page", "2"), Row { on: false, key: "debug".into(), value: "a#b".into() }],
            headers: vec![Row::new("Accept", "application/json"), Row::new("X-Url", "http://x.test:8080/a")],
            body_kind: BodyKind::Json,
            body: "{\n  \"name\": \"glint\"\n}".into(),
            form: Vec::new(),
            asserts: vec![
                status_ok(),
                Assert { on: true, kind: "jsonpath", arg: "$.name".into(), op: "==", value: "glint".into() },
                Assert { on: true, kind: "jsonpath", arg: "$.id".into(), op: ">=", value: "1".into() },
                Assert { on: true, kind: "jsonpath", arg: "$.code".into(), op: "==", value: "\"200\"".into() },
                Assert { on: true, kind: "jsonpath", arg: "$.id".into(), op: "==", value: "{{id}}".into() },
                Assert { on: false, kind: "jsonpath", arg: "$.gone".into(), op: "not exists", value: String::new() },
                Assert { on: true, kind: "header", arg: "Content-Type".into(), op: "contains", value: "json".into() },
                Assert { on: true, kind: "body", arg: String::new(), op: "contains", value: "say \"hi\"".into() },
            ],
        }
    }

    #[test]
    fn form_and_text_round_trip() {
        let req = sample();
        let text = to_hurl(&req);
        assert_eq!(parse_hurl(&text), Some(req), "{text}");
        assert_eq!(to_hurl(&parse_hurl(&text).unwrap()), text);

        let mut form = Request::new("http://pdf.test:8080/login");
        form.method = "PUT";
        form.body_kind = BodyKind::Form;
        form.form = vec![Row::new("email", "a@b.test"), Row::new("note", "x: y")];
        assert_eq!(parse_hurl(&to_hurl(&form)), Some(form));

        let mut raw = Request::new("http://pdf.test/raw");
        raw.body_kind = BodyKind::Raw;
        raw.body = "line one\n\n[Asserts] is just text here".into();
        assert_eq!(parse_hurl(&to_hurl(&raw)), Some(raw));

        let bare = Request::new("{{base_url}}/");
        assert_eq!(to_hurl(&bare), "GET {{base_url}}/\n");
        assert_eq!(parse_hurl(&to_hurl(&bare)), Some(bare));
    }

    #[test]
    fn reads_hand_written_files() {
        let r = parse_hurl("\nGET http://a.test/x\r\nAccept: */*\r\n[QueryStringParams]\r\nq: 1\r\n\r\nHTTP 201\r\n").unwrap();
        assert_eq!((r.method, r.url.as_str(), r.headers.len(), r.query.len()), ("GET", "http://a.test/x", 1, 1));
        assert_eq!(r.asserts, vec![Assert { value: "201".into(), ..status_ok() }]);

        let r = parse_hurl("POST http://a.test/x\n{\n  \"a\": [1, 2]\n}\nHTTP *\n[Asserts]\nstatus < 300\n").unwrap();
        assert_eq!(r.body_kind, BodyKind::Json);
        assert_eq!(r.body, "{\n  \"a\": [1, 2]\n}");
        assert_eq!(r.asserts[0].op, "<");
    }

    #[test]
    fn too_complex_files_stay_text() {
        let complex = [
            "",
            "GET http://a.test/1\nHTTP 200\n\nGET http://a.test/2\nHTTP 200\n",
            "GET http://a.test\nHTTP 200\n[Captures]\nid: jsonpath \"$.id\"\n",
            "GET http://a.test\n[Options]\nlocation: true\nHTTP 200\n",
            "# login first\nGET http://a.test\n",
            "GET http://a.test\nAccept: text/html # browsers\n",
            "GET http://a.test\n[BasicAuth]\nbob: secret\n",
            "GET http://a.test\nHTTP/2 200\n",
            "GET http://a.test\nHTTP 200\n[Asserts]\njsonpath \"$.items\" count == 3\n",
            "GET http://a.test\nHTTP 200\n[Asserts]\nxpath \"//h1\" exists\n",
            "GET http://a.test\nHTTP 200\n{\"expected\": true}\n",
            "GET http://a.test\n```graphql\nquery { a }\n```\n",
            "FETCH http://a.test\n",
        ];
        for text in complex {
            assert_eq!(parse_hurl(text), None, "{text}");
        }
    }

    #[test]
    fn folders_names_and_vars() {
        assert_eq!(collection_dir(Path::new("/www/pdf/public")), Path::new("/www/pdf/.hurl"));
        assert_eq!(collection_dir(Path::new("/www/pdf")), Path::new("/www/pdf/.hurl"));
        assert_eq!(clean_name(" ../login?.hurl "), Some("-login-".into()));
        assert_eq!(clean_name(" .. "), None);
        assert!(!is_ours(Path::new("/www/pdf"), Path::new("/www/pdf/index.hurl")));
        let vars = parse_vars("# note\napi_token = abc=def\n\nuser=bob\n");
        assert_eq!(vars, vec![Row::new("api_token", "abc=def"), Row::new("user", "bob")]);
        assert_eq!(vars_text(&vars), "api_token=abc=def\nuser=bob\n");
        assert!(sensitive("API_TOKEN") && sensitive("db_password") && !sensitive("user"));
    }

    #[test]
    fn explains_failures_in_plain_words() {
        let assert = "Assert failure\n  --> a.hurl:8:0\n   |\n 8 | jsonpath \"$.n\" == 4\n   |   actual:   integer <3>\n   |   expected: integer <4>\n   |";
        assert_eq!(plain_failure(assert), "expected integer 4, but got integer 3");
        let refused = "error: HTTP connection\n  --> a.hurl:1:5\n   |\n 1 | GET {{base_url}}/hello\n   |     ^^^^^^ (7) Failed to connect to 127.0.0.1:1 after 0 ms: Could not connect to server\n   |";
        let (what, hint) = friendly_error(refused);
        assert!(what.starts_with("Connection refused") && hint.contains("stack running"));
        assert!(friendly_error("error: HTTP connection\n | ^^^ (6) Could not resolve host: nope.invalid").0.contains("DNS"));
        assert!(friendly_error("error: HTTP connection\n | ^^^ (35) schannel: failed").0.contains("TLS"));
        assert!(friendly_error("error: Undefined variable\n | ^^^ you must set the variable base_url").0.contains("base_url"));
    }

    /// Real run: `GLINT_HURL_EXE=<hurl.exe> GLINT_HURL_URL=http://127.0.0.1:<port> cargo test hurl_live -- --ignored`
    /// against a server answering `GET /hello` with `{"name":"glint","items":[1,2,3]}`.
    #[test]
    #[ignore]
    fn hurl_live() {
        let exe = PathBuf::from(std::env::var("GLINT_HURL_EXE").expect("GLINT_HURL_EXE"));
        let url = std::env::var("GLINT_HURL_URL").expect("GLINT_HURL_URL");
        let dir = std::env::temp_dir().join(format!("glint-hurl-live-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let mut req = Request::new("{{base_url}}/hello");
        req.query.push(Row::new("q", "1"));
        req.asserts = vec![
            status_ok(),
            Assert { kind: "jsonpath", arg: "$.name".into(), value: "{{expected}}".into(), ..status_ok() },
            Assert { kind: "header", arg: "Content-Type".into(), op: "contains", value: "json".into(), ..status_ok() },
        ];
        let (good, bad, vars) = (dir.join("good.hurl"), dir.join("bad.hurl"), dir.join("vars.env"));
        fs::write(&good, to_hurl(&req)).unwrap();
        req.asserts.push(Assert { kind: "jsonpath", arg: "$.items[0]".into(), value: "9".into(), ..status_ok() });
        fs::write(&bad, to_hurl(&req)).unwrap();
        fs::write(&vars, "expected=glint\n").unwrap();
        let cancel = AtomicBool::new(false);

        let all = run_hurl(&exe, &[good.clone(), bad.clone()], &url, Some(&vars), &cancel).unwrap();
        let (g, b) = (&all[0], &all[1]);
        assert!(g.ok && g.error.is_none(), "{}", g.raw);
        assert_eq!(g.status, Some(200));
        assert!(g.body.contains("\"glint\"") && g.size == g.body.len());
        assert!(g.headers.iter().any(|(k, v)| k == "Content-Type" && v.contains("json")));
        assert_eq!(g.checks.len(), 3);
        assert!(g.checks.iter().all(|c| c.ok));
        assert!(g.curl.contains("/hello?q=1"), "{}", g.curl);

        assert!(!b.ok && b.status == Some(200) && b.error.is_none());
        let failed: Vec<&Check> = b.checks.iter().filter(|c| !c.ok).collect();
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].text, "jsonpath \"$.items[0]\" == 9");
        assert_eq!(failed[0].why, "expected integer 9, but got integer 1");

        let refused = run_hurl(&exe, &[good.clone()], "http://127.0.0.1:1", Some(&vars), &cancel).unwrap();
        assert!(!refused[0].ok && refused[0].status.is_none());
        assert!(refused[0].error.as_ref().unwrap().0.starts_with("Connection refused"), "{}", refused[0].raw);

        cancel.store(true, Ordering::Relaxed);
        assert!(run_hurl(&exe, &[good], &url, None, &cancel).unwrap_err().starts_with("Cancelled"));
        let _ = fs::remove_dir_all(&dir);
    }
}
