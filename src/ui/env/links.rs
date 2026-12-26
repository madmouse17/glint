//! Live link check (`.github/workflows/links.yml`): for every engine with a build for this
//! OS/arch, read its version index the way glint does and request the first byte of every
//! pinned URL and of the newest indexed release, with glint's user agent. Catches a host that
//! starts refusing glint (dev.mysql.com answering 403 to `glint`) or a moved archive.
//! Run: `cargo test --bin glint links -- --ignored --nocapture`

use std::process::{Command, Stdio};

use super::catalog::{self, merged, Release};
use super::engines::{Index, ENGINES};
use super::fetch::SYSTEM;

/// Did curl get its answer? Also when the server ignored the range and the body passed
/// `--max-filesize`: the HTTP code stands. curl says that with exit 63; Apple's curl 8.7.1
/// (the macOS arm64 runner) says it with 56 and the same message.
fn answered(exit: Option<i32>, stderr: &str) -> bool {
    matches!(exit, Some(0 | 63)) || (exit == Some(56) && stderr.contains("Maximum file size exceeded"))
}

#[test]
fn an_ignored_range_is_an_answer() {
    assert!(answered(Some(0), "") && answered(Some(63), ""));
    assert!(answered(Some(56), "curl: (56) Maximum file size exceeded"));
    assert!(!answered(Some(56), "curl: (56) Recv failure: Connection reset by peer") && !answered(None, ""));
}

/// What `fetch::download` sends, as a one-byte ranged GET: `Ok(code)` for 200/206.
fn probe(url: &str) -> Result<String, String> {
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let run = |extra: &[&str]| {
        let out = Command::new("curl")
            .args(["-sS", "-L", "--retry", "2", "--retry-all-errors", "--max-time", "60", "-A", "glint", "-o", null, "-w", "%{http_code}"])
            .args(extra)
            .arg(url)
            .stdin(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| format!("curl: {e}"))?;
        let code = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let said = String::from_utf8_lossy(&out.stderr);
        match out.status.code() {
            exit if answered(exit, &said) => Ok(code),
            // curl's own last line says why (`curl: (56) ...`); the number alone does not.
            other => Err(format!(
                "curl exit {}, HTTP {code}: {}",
                other.map_or(String::from("?"), |c| c.to_string()),
                said.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim()
            )),
        }
    };
    let code = run(&["-r", "0-0", "--max-filesize", "1048576"])?;
    let code = match code.as_str() {
        // Ranged GET refused or not allowed: a HEAD request instead.
        "405" | "416" | "501" => run(&["-I"])?,
        _ => code,
    };
    match code.as_str() {
        "200" | "206" => Ok(code),
        _ => Err(code),
    }
}

struct Row {
    engine: &'static str,
    version: String,
    url: String,
    status: Result<String, String>,
}

/// The release's URL, else the first mirror that answers (what an install would try).
fn check_release(engine: &'static str, rel: &Release, rows: &mut Vec<Row>) {
    let mut status = probe(&rel.url);
    if status.is_err() {
        if let Some(code) = super::fetch::urls(rel).iter().skip(1).find_map(|m| probe(m).ok().map(|c| format!("{c} via mirror {m}"))) {
            status = Ok(code);
        }
    }
    rows.push(Row { engine, version: rel.version.clone(), url: rel.url.clone(), status });
    for part in catalog::parts(rel.kind, &rel.version) {
        rows.push(Row { engine, version: rel.version.clone(), status: probe(&part), url: part });
    }
}

fn check_engine(engine: &'static super::engines::Engine) -> Vec<Row> {
    let mut rows = Vec::new();
    let Some(source) = engine.source() else { return rows };
    let mut seen: Vec<String> = Vec::new();
    for rel in catalog::pinned(engine.kind) {
        if !rel.url.starts_with(SYSTEM) && !seen.contains(&rel.url) {
            seen.push(rel.url.clone());
            check_release(engine.label, &rel, &mut rows);
        }
    }
    if !matches!(source.index, Index::None) {
        match catalog::fetch_index(engine.kind) {
            Ok(list) => {
                let all = merged(Vec::new(), list);
                let newest = all.iter().find(|r| r.tags.iter().any(|t| t == "latest")).or(all.first());
                if let Some(rel) = newest.filter(|r| !seen.contains(&r.url)) {
                    check_release(engine.label, rel, &mut rows);
                }
            }
            Err(e) => rows.push(Row { engine: engine.label, version: String::from("index"), url: String::new(), status: Err(e) }),
        }
    }
    rows
}

#[test]
#[ignore]
fn links() {
    let rows: Vec<Row> = std::thread::scope(|scope| {
        let jobs: Vec<_> = ENGINES.iter().map(|engine| scope.spawn(move || check_engine(engine))).collect();
        jobs.into_iter().flat_map(|job| job.join().unwrap()).collect()
    });
    let line = |r: &Row| {
        let status = match &r.status {
            Ok(code) => format!("ok {code}"),
            Err(e) => format!("BROKEN {e}"),
        };
        format!("| {:<26} | {:<14} | {:<28} | {} |", r.engine, r.version, status, r.url)
    };
    let header = format!("| {:<26} | {:<14} | {:<28} | url |", "engine", "version", "status");
    // The runners' curls differ, and so does what they make of an ignored range.
    let curl = Command::new("curl").arg("--version").output().map(|o| String::from_utf8_lossy(&o.stdout).lines().next().unwrap_or("").to_string()).unwrap_or_default();
    println!("{} {}: {} URLs checked with {curl}", std::env::consts::OS, std::env::consts::ARCH, rows.len());
    println!("{header}");
    for row in &rows {
        println!("{}", line(row));
    }
    let broken: Vec<String> = rows.iter().filter(|r| r.status.is_err()).map(line).collect();
    assert!(broken.is_empty(), "{} broken download link(s):\n{header}\n{}", broken.len(), broken.join("\n"));
}
