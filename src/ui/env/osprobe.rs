//! Read-only questions to the OS that the Doctor and the per-site processes need: who listens
//! on which port, which processes run (with parent and executable), is a PID alive, and
//! stopping one process tree. Windows uses the built-in tools (`netstat`, CIM, `tasklist`,
//! `taskkill`); Linux `ss`/`lsof` and `/proc`; macOS `lsof` and `ps`.

use std::path::PathBuf;
use std::process::{Command, Stdio};

use super::platform::run_hidden;

#[derive(Clone, Debug, PartialEq)]
pub struct Proc {
    pub pid: u32,
    pub ppid: u32,
    pub name: String,
    pub exe: Option<PathBuf>,
}

fn output(cmd: &mut Command) -> Option<String> {
    let out = run_hidden(cmd).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The port of `addr:port`, `[::]:port` or `*.port` (macOS `lsof`/`netstat` style).
fn port_of(addr: &str) -> Option<u16> {
    addr.rsplit([':', '.']).next()?.parse().ok()
}

/// `netstat -ano` (Windows): (port, pid) of every listening TCP socket.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn parse_netstat(text: &str) -> Vec<(u16, u32)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() == 5 && cols[0].eq_ignore_ascii_case("TCP") && cols[3] == "LISTENING" {
            if let (Some(port), Ok(pid)) = (port_of(cols[1]), cols[4].parse()) {
                if !out.contains(&(port, pid)) {
                    out.push((port, pid));
                }
            }
        }
    }
    out
}

/// `ss -ltnpH` (Linux). Sockets of other users carry no `pid=` without root: they are skipped.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn parse_ss(text: &str) -> Vec<(u16, u32)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        let Some(port) = cols.get(3).and_then(|a| port_of(a)) else { continue };
        let Some(rest) = line.split("pid=").nth(1) else { continue };
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if let Ok(pid) = digits.parse() {
            if !out.contains(&(port, pid)) {
                out.push((port, pid));
            }
        }
    }
    out
}

/// `lsof -nP -iTCP -sTCP:LISTEN` (macOS, Linux fallback).
#[cfg_attr(windows, allow(dead_code))]
pub fn parse_lsof(text: &str) -> Vec<(u16, u32)> {
    let mut out = Vec::new();
    for line in text.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 9 {
            continue;
        }
        let name = cols[cols.len() - 2];
        if let (Some(port), Ok(pid)) = (port_of(name), cols[1].parse()) {
            if !out.contains(&(port, pid)) {
                out.push((port, pid));
            }
        }
    }
    out
}

/// (port, pid) of every listening TCP socket the OS lets this user see.
pub fn listeners() -> Vec<(u16, u32)> {
    #[cfg(windows)]
    {
        output(Command::new("netstat").arg("-ano")).map(|t| parse_netstat(&t)).unwrap_or_default()
    }
    #[cfg(not(windows))]
    {
        let lsof = || output(Command::new("lsof").args(["-nP", "-iTCP", "-sTCP:LISTEN"])).map(|t| parse_lsof(&t)).unwrap_or_default();
        if cfg!(target_os = "linux") {
            let ss = output(Command::new("ss").arg("-ltnpH")).map(|t| parse_ss(&t)).unwrap_or_default();
            if !ss.is_empty() {
                return ss;
            }
        }
        lsof()
    }
}

/// `pid<TAB>ppid<TAB>name<TAB>exe` lines, as the Windows CIM query prints them.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn parse_process_lines(text: &str) -> Vec<Proc> {
    text.lines()
        .filter_map(|line| {
            let mut cols = line.trim_end_matches('\r').splitn(4, '\t');
            let pid = cols.next()?.trim().parse().ok()?;
            let ppid = cols.next()?.trim().parse().unwrap_or(0);
            let name = cols.next()?.trim().to_string();
            let exe = cols.next().map(str::trim).filter(|s| !s.is_empty()).map(PathBuf::from);
            Some(Proc { pid, ppid, name, exe })
        })
        .collect()
}

/// Every process with its parent and executable (when the OS tells this user).
pub fn processes() -> Vec<Proc> {
    #[cfg(windows)]
    {
        let script = "[Console]::OutputEncoding = [Text.Encoding]::UTF8; \
            Get-CimInstance Win32_Process | ForEach-Object { \"$($_.ProcessId)`t$($_.ParentProcessId)`t$($_.Name)`t$($_.ExecutablePath)\" }";
        output(Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", script]))
            .map(|t| parse_process_lines(&t))
            .unwrap_or_default()
    }
    #[cfg(target_os = "linux")]
    {
        let mut out = Vec::new();
        for entry in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
            let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else { continue };
            let dir = entry.path();
            let stat = std::fs::read_to_string(dir.join("stat")).unwrap_or_default();
            // `pid (comm) state ppid ...`; comm may hold spaces and parentheses.
            let ppid = stat.rsplit_once(')').and_then(|(_, rest)| rest.split_whitespace().nth(1)).and_then(|s| s.parse().ok()).unwrap_or(0);
            let name = std::fs::read_to_string(dir.join("comm")).unwrap_or_default().trim().to_string();
            out.push(Proc { pid, ppid, name, exe: std::fs::read_link(dir.join("exe")).ok() });
        }
        out
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        let text = output(Command::new("ps").args(["-axo", "pid=,ppid=,comm="])).unwrap_or_default();
        text.lines()
            .filter_map(|line| {
                let mut cols = line.split_whitespace();
                let pid = cols.next()?.parse().ok()?;
                let ppid = cols.next()?.parse().unwrap_or(0);
                let comm: Vec<&str> = cols.collect();
                let comm = comm.join(" ");
                let exe = PathBuf::from(&comm);
                let name = exe.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(comm.clone());
                Some(Proc { pid, ppid, name, exe: exe.is_absolute().then_some(exe) })
            })
            .collect()
    }
}

/// The image name of a live process; `None` when it is gone.
pub fn process_name(pid: u32) -> Option<String> {
    #[cfg(windows)]
    {
        let text = output(Command::new("tasklist").args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"]))?;
        let line = text.lines().find(|l| l.contains(&format!("\"{pid}\"")))?;
        Some(line.split("\",\"").next()?.trim_start_matches('"').to_string())
    }
    #[cfg(not(windows))]
    {
        let text = output(Command::new("ps").args(["-p", &pid.to_string(), "-o", "comm="]))?;
        let name = text.trim();
        (!name.is_empty()).then(|| name.rsplit('/').next().unwrap_or(name).to_string())
    }
}

pub fn pid_alive(pid: u32) -> bool {
    pid != 0 && process_name(pid).is_some()
}

/// Stops a process and its children (`npm` starts `node`, `cmd` starts the program).
pub fn kill_tree(pid: u32) {
    kill(pid, true);
}

/// Stops a process; with `tree: false` its children keep running.
pub fn kill(pid: u32, tree: bool) {
    #[cfg(windows)]
    {
        let pid = pid.to_string();
        let args: &[&str] = if tree { &["/PID", &pid, "/T", "/F"] } else { &["/PID", &pid, "/F"] };
        let _ = run_hidden(Command::new("taskkill").args(args))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(not(windows))]
    {
        // Site processes start in their own process group (pgid = pid): signal the group.
        let targets = if tree { vec![format!("-{pid}"), pid.to_string()] } else { vec![pid.to_string()] };
        for target in targets {
            let _ = Command::new("kill").args(["-TERM", "--", &target]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
        }
    }
}

/// Is `pid`, or one of its ancestors, in `roots`? Workers of a server are its children.
pub fn descends_from(pid: u32, roots: &[u32], procs: &[Proc]) -> bool {
    let mut current = pid;
    for _ in 0..16 {
        if roots.contains(&current) {
            return true;
        }
        match procs.iter().find(|p| p.pid == current) {
            Some(p) if p.ppid != 0 && p.ppid != current => current = p.ppid,
            _ => return false,
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn netstat_lines() {
        let text = "\nActive Connections\n\n  Proto  Local Address          Foreign Address        State           PID\n  TCP    0.0.0.0:80             0.0.0.0:0              LISTENING       9064\n  TCP    [::]:3306              [::]:0                 LISTENING       21908\n  TCP    127.0.0.1:5000         127.0.0.1:60000        ESTABLISHED     12\n  UDP    0.0.0.0:5353           *:*                                    44\n  TCP    [::]:80                [::]:0                 LISTENING       9064\n";
        assert_eq!(parse_netstat(text), vec![(80, 9064), (3306, 21908)]);
    }

    #[test]
    fn ss_and_lsof_lines() {
        let ss = "LISTEN 0 511 0.0.0.0:80 0.0.0.0:* users:((\"nginx\",pid=123,fd=6),(\"nginx\",pid=124,fd=6))\nLISTEN 0 80 [::]:3306 [::]:*\nLISTEN 0 4096 127.0.0.1:6379 0.0.0.0:* users:((\"redis-server\",pid=77,fd=6))\n";
        assert_eq!(parse_ss(ss), vec![(80, 123), (6379, 77)]);
        let lsof = "COMMAND   PID USER   FD   TYPE DEVICE SIZE/OFF NODE NAME\nhttpd    4242 me    4u  IPv6 0x1      0t0  TCP *:8080 (LISTEN)\nmysqld    501 me   21u  IPv4 0x2      0t0  TCP 127.0.0.1:3306 (LISTEN)\n";
        assert_eq!(parse_lsof(lsof), vec![(8080, 4242), (3306, 501)]);
    }

    #[test]
    fn process_lines_and_ancestry() {
        let procs = parse_process_lines("10\t1\thttpd.exe\tC:\\g\\apps\\apache\\bin\\httpd.exe\r\n11\t10\thttpd.exe\tC:\\g\\apps\\apache\\bin\\httpd.exe\r\n12\t0\tSystem\t\r\nbad line\n");
        assert_eq!(procs.len(), 3);
        assert_eq!(procs[2].exe, None);
        assert!(descends_from(11, &[10], &procs));
        assert!(!descends_from(12, &[10], &procs));
    }

    #[test]
    fn live_pid() {
        assert!(pid_alive(std::process::id()));
        assert!(process_name(std::process::id()).is_some_and(|n| n.to_lowercase().contains("glint")));
        assert!(!pid_alive(0));
    }
}
