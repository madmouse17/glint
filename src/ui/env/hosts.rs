use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::platform::run_hidden;
use super::sites::validate_host;

const BEGIN: &str = "# glint-begin";
const END: &str = "# glint-end";

fn dominant_eol(text: &str) -> &'static str {
    let crlf = text.matches("\r\n").count();
    let lf = text.matches('\n').count() - crlf;
    if crlf > lf {
        "\r\n"
    } else {
        "\n"
    }
}

/// Byte range of the managed block, end marker line included.
fn block_range(text: &str) -> Option<(usize, usize)> {
    let mut begin = None;
    let mut pos = 0;
    for chunk in text.split_inclusive('\n') {
        let line = chunk.trim_end_matches(['\r', '\n']);
        if line == BEGIN && begin.is_none() {
            begin = Some(pos);
        } else if line == END {
            if let Some(start) = begin {
                return Some((start, pos + chunk.len()));
            }
        }
        pos += chunk.len();
    }
    None
}

/// Host names listed inside the managed block.
pub fn managed_hosts(content: &str) -> Vec<String> {
    let Some((start, end)) = block_range(content) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in content[start..end].lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(host) = line.split_whitespace().nth(1) {
            out.push(host.to_string());
        }
    }
    out
}

fn block(hosts: &[String], eol: &str) -> String {
    let mut out = String::new();
    out.push_str(BEGIN);
    out.push_str(eol);
    for host in hosts {
        out.push_str("127.0.0.1 ");
        out.push_str(host);
        out.push_str(eol);
    }
    out.push_str(END);
    out.push_str(eol);
    out
}

pub fn merge(existing: &str, hosts: &[String]) -> String {
    let eol = dominant_eol(existing);
    let block = block(hosts, eol);
    match block_range(existing) {
        Some((start, end)) => format!("{}{}{}", &existing[..start], block, &existing[end..]),
        None => {
            let mut out = String::from(existing);
            if !out.is_empty() && !out.ends_with('\n') {
                out.push_str(eol);
            }
            out.push_str(&block);
            out
        }
    }
}

pub fn foreign_conflicts(existing: &str, hosts: &[String]) -> Vec<String> {
    let range = block_range(existing);
    let mut out: Vec<String> = Vec::new();
    let mut pos = 0;
    for line in existing.split_inclusive('\n') {
        let inside = range.is_some_and(|(start, end)| pos >= start && pos < end);
        if !inside {
            let line = line.trim();
            if !line.is_empty() && !line.starts_with('#') {
                for name in line.split_whitespace().skip(1) {
                    let listed = hosts.iter().any(|host| host.eq_ignore_ascii_case(name));
                    let seen = out.iter().any(|host| host.eq_ignore_ascii_case(name));
                    if listed && !seen {
                        out.push(String::from(name));
                    }
                }
            }
        }
        pos += line.len();
    }
    out
}

fn validate_lines(content: &str) -> Result<(), String> {
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line == BEGIN || line == END {
            continue;
        }
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() != 2 {
            return Err(format!("bad hosts line: {line}"));
        }
        if cols[0] != "127.0.0.1" && cols[0] != "::1" {
            return Err(format!("bad hosts line: {line}"));
        }
        validate_host(cols[1]).map_err(|e| format!("bad hosts line: {e}"))?;
    }
    Ok(())
}

pub fn validate_block(content: &str) -> Result<(), String> {
    match block_range(content) {
        Some((start, end)) => validate_lines(&content[start..end]),
        None => validate_lines(content),
    }
}

pub fn system_content() -> Result<String, String> {
    let path = hosts_path()?;
    fs::read_to_string(&path).map_err(|e| format!("could not read {}: {e}", path.display()))
}

fn hosts_path() -> Result<PathBuf, String> {
    let root = env::var_os("SystemRoot")
        .map(PathBuf::from)
        .ok_or_else(|| String::from("SystemRoot is not set"))?;
    Ok(root
        .join("System32")
        .join("drivers")
        .join("etc")
        .join("hosts"))
}

fn clear_readonly(path: &Path) {
    if let Ok(meta) = fs::metadata(path) {
        let mut perm = meta.permissions();
        if perm.readonly() {
            perm.set_readonly(false);
            let _ = fs::set_permissions(path, perm);
        }
    }
}

pub fn apply_from_file(tmp: &Path) -> i32 {
    let err_path = PathBuf::from(format!("{}.err", tmp.display()));
    let _ = fs::remove_file(&err_path);
    match apply_inner(tmp) {
        Ok(()) => 0,
        Err(e) => {
            let _ = fs::write(&err_path, &e);
            1
        }
    }
}

fn apply_inner(tmp: &Path) -> Result<(), String> {
    let content =
        fs::read_to_string(tmp).map_err(|e| format!("could not read {}: {e}", tmp.display()))?;
    validate_block(&content)?;
    // The helper only trusts the managed host list, never a caller-supplied file.
    let wanted = managed_hosts(&content);
    let hosts = hosts_path()?;
    let current = fs::read_to_string(&hosts)
        .map_err(|e| format!("could not read {}: {e}", hosts.display()))?;
    let merged = merge(&current, &wanted);
    let bak = hosts.with_file_name("hosts.glint.bak");
    let staged = hosts.with_file_name("hosts.glint.tmp");
    clear_readonly(&hosts);
    fs::copy(&hosts, &bak).map_err(|e| format!("could not back up hosts: {e}"))?;
    clear_readonly(&staged);
    fs::write(&staged, &merged).map_err(|e| format!("could not write hosts: {e}"))?;
    fs::rename(&staged, &hosts).map_err(|e| format!("could not replace hosts: {e}"))?;
    Ok(())
}

fn ps_quote(value: &str) -> String {
    value.replace('\'', "''")
}

pub fn apply_elevated(new_content: &str) -> Result<(), String> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = env::temp_dir().join(format!("glint-hosts-{stamp}.txt"));
    fs::write(&tmp, new_content).map_err(|e| format!("could not write {}: {e}", tmp.display()))?;
    let err_path = PathBuf::from(format!("{}.err", tmp.display()));
    let exe = env::current_exe().map_err(|e| format!("could not find glint.exe: {e}"))?;
    let script = format!(
        "$p = Start-Process -FilePath '{}' -ArgumentList '--apply-hosts',{} -Verb RunAs -Wait -PassThru; exit $p.ExitCode",
        ps_quote(&exe.to_string_lossy()),
        ps_quote(&format!("\"{}\"", tmp.to_string_lossy()))
    );
    let code = run_hidden(&mut {
        let mut cmd = Command::new("powershell");
        cmd.args(["-NoProfile", "-Command", &script]);
        cmd
    })
    .status()
    .map_err(|e| format!("could not start powershell: {e}"))?
    .code()
    .unwrap_or(1);
    let err = fs::read_to_string(&err_path).ok();
    let _ = fs::remove_file(&tmp);
    let _ = fs::remove_file(&err_path);
    match (code, err) {
        (0, _) => Ok(()),
        (_, Some(err)) => Err(err),
        _ => Err(String::from("cancelled")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hosts(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| String::from(*s)).collect()
    }

    #[test]
    fn keeps_foreign() {
        let existing = "\u{feff}127.0.0.1 a.test\r\n";
        let merged = merge(existing, &hosts(&["b.test"]));
        assert!(merged.starts_with(existing), "{merged:?}");
        assert!(
            merged.contains("# glint-begin\r\n127.0.0.1 b.test\r\n# glint-end\r\n"),
            "{merged:?}"
        );
    }

    #[test]
    fn keeps_trailing_foreign_line_crlf() {
        let existing = "# glint-begin\r\n127.0.0.1 a.test\r\n# glint-end\r\n10.0.0.1 nas\r\n";
        let once = merge(existing, &hosts(&["b.test"]));
        let twice = merge(&once, &hosts(&["b.test"]));
        assert_eq!(once, twice, "{once:?}");
        assert!(
            twice.ends_with("# glint-end\r\n10.0.0.1 nas\r\n"),
            "{twice:?}"
        );
        assert_eq!(managed_hosts(&twice), hosts(&["b.test"]));
    }

    #[test]
    fn replaces_block() {
        let once = merge("127.0.0.1 a.test\n", &hosts(&["b.test"]));
        let twice = merge(&once, &[]);
        assert_eq!(twice.matches(BEGIN).count(), 1, "{twice:?}");
        assert_eq!(twice.matches(END).count(), 1, "{twice:?}");
        assert!(twice.contains("# glint-begin\n# glint-end\n"), "{twice:?}");
    }

    #[test]
    fn conflict() {
        assert_eq!(
            foreign_conflicts("127.0.0.1 a.test\n", &hosts(&["a.test"])),
            hosts(&["a.test"])
        );
    }

    #[test]
    fn rejects_injection() {
        assert!(validate_block("0.0.0.0 x.test\n").is_err());
        assert!(validate_block("127.0.0.1 x.test evil\n").is_err());
    }
}
