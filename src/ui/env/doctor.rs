//! System > Doctor: "why does my site not work?" on one page. Every check is read-only and
//! runs on a worker thread; a fix runs only on its own button (the hosts fix asks for UAC,
//! Defender is only ever advised). Also the instance lock: one glint per data root manages
//! services; a second window warns and leaves the first one's services alone.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use eframe::egui::{self, RichText, Ui};

use super::super::icons::Icon;
use super::super::theme::{Glass, Palette};
use super::super::{action_button, badge, card, card_title, ghost_button, open_path};
use super::engines::{self, PHP_BASE};
use super::osprobe::{self, Proc};
use super::paths::Kind;
use super::{hosts, platform, EnvState};

#[cfg_attr(not(windows), allow(dead_code))]
pub const VC_REDIST_URL: &str = "https://learn.microsoft.com/cpp/windows/latest-supported-vc-redist";

/// Server binaries glint starts; one from glint's apps dir without a pid file is an orphan.
/// CLI tools (`php`, `node`, `composer`) are left out: terminals run those through the shims.
const SERVERS: [&str; 10] = ["httpd", "nginx", "mysqld", "mariadbd", "php-cgi", "redis-server", "memcached", "mailpit", "postgres", "pg_ctl"];

// ---- instance lock ------------------------------------------------------------------------

/// `<root>/glint.lock` holds the PID of the glint that manages this data root.
pub struct Instance {
    /// Another live glint owns the root: this one must not adopt or stop its services.
    pub other: Option<u32>,
    path: PathBuf,
    owned: bool,
    me: u32,
}

impl Instance {
    pub fn acquire(root: &Path) -> Self {
        Self::acquire_as(root, std::process::id())
    }

    /// `glint env`: sees the window that holds the lock, never takes or removes it.
    pub fn observe(root: &Path) -> Self {
        let (path, me) = (root.join("glint.lock"), std::process::id());
        Self { other: holder(&path, me), path, owned: false, me }
    }

    fn acquire_as(root: &Path, me: u32) -> Self {
        let path = root.join("glint.lock");
        if let Some(pid) = holder(&path, me) {
            return Self { other: Some(pid), path, owned: false, me };
        }
        let _ = fs::create_dir_all(root);
        let owned = fs::write(&path, me.to_string()).is_ok();
        let _ = fs::remove_file(root.join("glint.show"));
        Self { other: None, path, owned, me }
    }
}

/// A second `glint --ui` asks the glint holding `root` to show its window (it may be hidden in
/// the tray) and waits for it to take the request. False: nobody holds the root, or no answer.
pub fn ask_to_show(root: &Path) -> bool {
    let (lock, me) = (root.join("glint.lock"), std::process::id());
    let Some(pid) = holder(&lock, me) else {
        return false;
    };
    // Windows only lets the foreground process hand focus on; without this the window would
    // come back behind others.
    #[cfg(windows)]
    {
        extern "system" {
            fn AllowSetForegroundWindow(pid: u32) -> i32;
        }
        unsafe { AllowSetForegroundWindow(pid) };
    }
    #[cfg(not(windows))]
    let _ = pid;
    let request = root.join("glint.show");
    if fs::write(&request, "").is_err() {
        return false;
    }
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while std::time::Instant::now() < until {
        if !request.exists() {
            return true;
        }
        // The holder quit (an update relaunching glint): open a window here.
        if holder(&lock, me).is_none() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    // An older glint never answers, or the holder exited: take the request back and open a window.
    let _ = fs::remove_file(&request);
    false
}

impl Instance {
    /// The holder's side: true once per request.
    pub fn take_show_request(&self, root: &Path) -> bool {
        self.other.is_none() && fs::remove_file(root.join("glint.show")).is_ok()
    }
}

/// The live glint other than `me` whose PID the lock file holds.
fn holder(path: &Path, me: u32) -> Option<u32> {
    let pid = fs::read_to_string(path).ok()?.trim().parse::<u32>().ok()?;
    (pid != me && osprobe::process_name(pid).is_some_and(|n| n.to_lowercase().contains("glint"))).then_some(pid)
}

impl Drop for Instance {
    fn drop(&mut self) {
        let mine = fs::read_to_string(&self.path).ok().is_some_and(|t| t.trim() == self.me.to_string());
        if self.owned && mine {
            let _ = fs::remove_file(&self.path);
        }
    }
}

// ---- checks -------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Pass,
    Warn,
    Fail,
    Info,
}

impl Level {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Pass => "PASS",
            Self::Warn => "WARN",
            Self::Fail => "FAIL",
            Self::Info => "INFO",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Fix {
    None,
    /// Opens an official page in the browser (only the Windows VC++ check uses it today).
    #[cfg_attr(not(windows), allow(dead_code))]
    Open(&'static str, String),
    /// Rewrites glint's hosts block (one prompt for admin rights).
    Hosts,
    /// Adds glint's shim folder to the user PATH.
    ShimPath,
    /// Stops processes glint started but no longer tracks.
    Stop(Vec<u32>),
    /// Deletes pid files whose process is gone.
    RemovePidFiles(Vec<PathBuf>),
    /// What to do, in words.
    Note(String),
    /// A command to paste (shown selectable, with a Copy button).
    #[cfg_attr(not(windows), allow(dead_code))]
    Command(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Check {
    pub title: String,
    pub level: Level,
    pub detail: String,
    pub fix: Fix,
}

/// The page's order: what needs a hand is not below a row of passes.
fn problems_first(checks: &[Check]) -> Vec<&Check> {
    let mut order: Vec<&Check> = checks.iter().collect();
    order.sort_by_key(|c| match c.level {
        Level::Fail => 0,
        Level::Warn => 1,
        Level::Info => 2,
        Level::Pass => 3,
    });
    order
}

fn check(level: Level, title: impl Into<String>, detail: impl Into<String>, fix: Fix) -> Check {
    Check { title: title.into(), level, detail: detail.into(), fix }
}

/// What the worker needs, copied from the UI state.
pub struct Input {
    pub root: PathBuf,
    pub apps: PathBuf,
    pub pid_dirs: Vec<PathBuf>,
    /// (label, port, the engine is installed).
    pub ports: Vec<(String, u16, bool)>,
    pub shim_dir: PathBuf,
    pub hosts: Vec<String>,
    pub other_instance: Option<u32>,
    /// glint's Rust is installed: check the linker and which `cargo` wins.
    pub rust: bool,
}

pub(super) fn under(path: &Path, dir: &Path) -> bool {
    let norm = |p: &Path| {
        let s = p.to_string_lossy().replace('\\', "/");
        if cfg!(windows) {
            s.to_lowercase()
        } else {
            s
        }
    };
    let (path, dir) = (norm(path), norm(dir));
    path.starts_with(&format!("{}/", dir.trim_end_matches('/')))
}

pub(super) fn stem(name: &str) -> String {
    name.to_lowercase().trim_end_matches(".exe").to_string()
}

/// (pid file, pid, alive) for every `*.pid` glint keeps; `procs` is the live process list.
fn pid_files(dirs: &[PathBuf], procs: &[Proc]) -> Vec<(PathBuf, u32, bool)> {
    let mut out = Vec::new();
    for dir in dirs {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("pid") {
                continue;
            }
            if let Some(pid) = fs::read_to_string(&path).ok().and_then(|t| t.trim().parse::<u32>().ok()) {
                let alive = if procs.is_empty() { osprobe::pid_alive(pid) } else { procs.iter().any(|p| p.pid == pid) };
                out.push((path, pid, alive));
            }
        }
    }
    out
}

/// PIDs of the `*.pid` files whose process is alive.
pub(super) fn live_pids(dirs: &[PathBuf], procs: &[Proc]) -> Vec<u32> {
    pid_files(dirs, procs).into_iter().filter(|(_, _, alive)| *alive).map(|(_, pid, _)| pid).collect()
}

/// glint's own processes: one a live pid file names (or its child), or one run from `apps`.
pub(super) fn ours<'a>(live: &'a [u32], apps: &'a Path, procs: &'a [Proc]) -> impl Fn(u32) -> bool + 'a {
    move |pid| osprobe::descends_from(pid, live, procs) || procs.iter().any(|p| p.pid == pid && p.exe.as_ref().is_some_and(|e| under(e, apps)))
}

/// Port rows: one per port someone else holds, one summary for the rest.
pub fn port_checks(ports: &[(String, u16, bool)], listeners: &[(u16, u32)], procs: &[Proc], ours: &dyn Fn(u32) -> bool) -> Vec<Check> {
    let mut out = Vec::new();
    let mut fine = Vec::new();
    for (label, port, installed) in ports {
        let owners: Vec<u32> = listeners.iter().filter(|(p, _)| p == port).map(|(_, pid)| *pid).collect();
        if owners.is_empty() {
            if super::super::services::port_open(*port) {
                out.push(check(Level::Warn, format!("Port {port} ({label}) is in use"), "Something listens there, but the OS does not say which process (another user's process?).", Fix::Note(format!("Stop the program on port {port}, or change the {label} port on the Ports page."))));
            } else {
                fine.push(format!("{port} free"));
            }
            continue;
        }
        if owners.iter().all(|pid| ours(*pid)) {
            fine.push(format!("{port} glint"));
            continue;
        }
        let who: Vec<String> = owners
            .iter()
            .filter(|pid| !ours(**pid))
            .map(|pid| match procs.iter().find(|p| p.pid == *pid) {
                Some(p) => match &p.exe {
                    Some(exe) => format!("{} PID {pid} ({})", p.name, exe.display()),
                    None => format!("{} PID {pid}", p.name),
                },
                None => format!("PID {pid}"),
            })
            .collect();
        out.push(check(
            if *installed { Level::Fail } else { Level::Warn },
            format!("Port {port} ({label}) is used by {}", who.join(", ")),
            if *installed { "glint cannot start this service while that program holds the port." } else { "Not installed in glint yet; it will clash once it is." },
            Fix::Note(format!("Stop that program (e.g. quit Laragon/XAMPP), or change the {label} port on the Ports page, then press Re-run.")),
        ));
    }
    if !fine.is_empty() {
        out.insert(0, check(Level::Pass, format!("{} ports free or used by glint", fine.len()), fine.join(", "), Fix::None));
    }
    out
}

/// The directory a bare `name` runs from, in PATH order (Windows: `.com/.exe/.bat/.cmd`).
pub fn resolve_on(path: &[PathBuf], name: &str, windows: bool) -> Option<(usize, PathBuf)> {
    let names: Vec<String> = if windows { [".com", ".exe", ".bat", ".cmd"].iter().map(|e| format!("{name}{e}")).collect() } else { vec![name.to_string()] };
    for (i, dir) in path.iter().enumerate() {
        for n in &names {
            let file = dir.join(n);
            if file.is_file() {
                return Some((i, file));
            }
        }
    }
    None
}

fn same_dir(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        let s = p.to_string_lossy().replace('\\', "/").trim_end_matches('/').to_string();
        if cfg!(windows) {
            s.to_lowercase()
        } else {
            s
        }
    };
    norm(a) == norm(b)
}

/// PATH rows for `php` and `composer`: does glint's shim win?
pub fn path_checks(path: &[PathBuf], machine_len: usize, shim_dir: &Path, windows: bool) -> Vec<Check> {
    let Some(shim_at) = path.iter().position(|d| same_dir(d, shim_dir)) else {
        return vec![check(
            Level::Warn,
            "glint's command shims are not on PATH",
            format!("{} is missing from PATH: new terminals do not find glint's php, composer, mysql.", shim_dir.display()),
            Fix::ShimPath,
        )];
    };
    let mut out = Vec::new();
    for name in ["php", "composer"] {
        match resolve_on(path, name, windows) {
            Some((i, file)) if i < shim_at => {
                let scope = if i < machine_len { "the machine (system) PATH, which Windows puts before the user PATH" } else { "the user PATH, before glint's entry" };
                out.push(check(
                    Level::Warn,
                    format!("`{name}` runs {}", file.display()),
                    format!("Its folder is in {scope}, so it wins over glint's shim in {}.", shim_dir.display()),
                    Fix::Note(format!(
                        "Move {} above {} in Environment Variables (or remove that entry), then open a new terminal.",
                        shim_dir.display(),
                        file.parent().map(|d| d.display().to_string()).unwrap_or_default()
                    )),
                ));
            }
            Some((_, file)) if same_dir(file.parent().unwrap_or(&file), shim_dir) => {
                out.push(check(Level::Pass, format!("`{name}` runs glint's shim"), file.display().to_string(), Fix::None));
            }
            Some((_, file)) => out.push(check(Level::Info, format!("`{name}` runs {}", file.display()), "glint has no shim for it (install the engine in Environment).", Fix::None)),
            None => out.push(check(Level::Info, format!("`{name}` is not on PATH"), "Install it in Environment to get a shim.", Fix::None)),
        }
    }
    out
}

/// Every `cargo` on PATH in order: glint's shim, the user's own rustup (`~/.cargo/bin`), ...
/// Only reported; glint never reorders PATH.
pub fn cargo_check(path: &[PathBuf], shim_dir: &Path, windows: bool) -> Check {
    let all: Vec<PathBuf> = path.iter().filter_map(|d| resolve_on(std::slice::from_ref(d), "cargo", windows)).map(|(_, f)| f).collect();
    let Some(first) = all.first() else {
        return check(Level::Info, "`cargo` is not on PATH", format!("Add {} to PATH (Environment > Command line) to use glint's Rust in new terminals.", shim_dir.display()), Fix::None);
    };
    let order: Vec<String> = all.iter().enumerate().map(|(i, f)| format!("{}. {}", i + 1, f.display())).collect();
    let detail = format!("PATH order: {}", order.join("; "));
    if same_dir(first.parent().unwrap_or(first), shim_dir) {
        let level = if all.len() > 1 { Level::Info } else { Level::Pass };
        check(level, "`cargo` runs glint's shim", format!("{detail}. Later entries (another Rust) are not used by new terminals."), Fix::None)
    } else {
        check(
            Level::Warn,
            format!("`cargo` runs {}, not glint's Rust", first.display()),
            format!("{detail}. glint leaves PATH as it is; the glint Terminal and site processes still use glint's Rust."),
            Fix::Note(format!("To use glint's Rust in every terminal, move {} above {} in PATH.", shim_dir.display(), first.parent().map(|d| d.display().to_string()).unwrap_or_default())),
        )
    }
}

/// `link.exe` of a Visual Studio (Build Tools) with the x64 C++ tools, found through vswhere.
#[cfg(windows)]
pub fn msvc_install() -> Option<PathBuf> {
    let programs = PathBuf::from(std::env::var_os("ProgramFiles(x86)").unwrap_or_else(|| r"C:\Program Files (x86)".into()));
    let mut cmd = std::process::Command::new(programs.join(r"Microsoft Visual Studio\Installer\vswhere.exe"));
    platform::run_hidden(&mut cmd).args(["-products", "*", "-requires", "Microsoft.VisualStudio.Component.VC.Tools.x86.x64", "-property", "installationPath"]);
    let out = cmd.stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output().ok()?;
    String::from_utf8_lossy(&out.stdout).lines().map(str::trim).filter(|l| !l.is_empty()).find_map(|install| {
        let tools = Path::new(install).join(r"VC\Tools\MSVC");
        fs::read_dir(tools).ok()?.flatten().map(|v| v.path().join(r"bin\Hostx64\x64\link.exe")).find(|l| l.is_file())
    })
}

#[cfg_attr(not(windows), allow(dead_code))]
fn msvc_check(link: Option<PathBuf>) -> Check {
    match link {
        Some(link) => check(Level::Pass, "MSVC linker for Rust found", link.display().to_string(), Fix::None),
        None => check(
            Level::Warn,
            "MSVC linker (link.exe) for Rust is missing",
            "Rust's default Windows toolchain (x86_64-pc-windows-msvc) links with link.exe from Visual Studio Build Tools, workload \"Desktop development with C++\"; without it `cargo build` fails with \"linker `link.exe` not found\". Or install stable-x86_64-pc-windows-gnu from Environment > Rust (no Visual Studio needed).",
            Fix::Open("Open Build Tools page", String::from("https://visualstudio.microsoft.com/visual-cpp-build-tools/")),
        ),
    }
}

/// Expected glint hosts vs the managed block in the hosts file.
pub fn hosts_check(content: &str, wanted: &[String]) -> Check {
    let mut have = hosts::managed_hosts(content);
    let mut want = wanted.to_vec();
    have.sort();
    want.sort();
    if have == want {
        let foreign = hosts::foreign_conflicts(content, wanted);
        if foreign.is_empty() {
            check(Level::Pass, "hosts file matches the site list", format!("{} site host(s) in glint's block", want.len()), Fix::None)
        } else {
            check(Level::Warn, "hosts file maps site hosts outside glint's block", foreign.join(", "), Fix::Note(String::from("Remove those lines from the hosts file; glint's block already maps them.")))
        }
    } else {
        let missing: Vec<&String> = want.iter().filter(|h| !have.contains(h)).collect();
        let extra: Vec<&String> = have.iter().filter(|h| !want.contains(h)).collect();
        let mut detail = Vec::new();
        if !missing.is_empty() {
            detail.push(format!("missing: {}", missing.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")));
        }
        if !extra.is_empty() {
            detail.push(format!("left over: {}", extra.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")));
        }
        check(Level::Fail, "hosts file does not match the site list", detail.join("; "), Fix::Hosts)
    }
}

fn data_root_check(root: &Path) -> Vec<Check> {
    let mut out = Vec::new();
    let probe = root.join(".glint-doctor-probe");
    let writable = fs::create_dir_all(root).and_then(|_| fs::write(&probe, b"ok")).is_ok();
    let _ = fs::remove_file(&probe);
    out.push(if writable {
        check(Level::Pass, "Data root is writable", root.display().to_string(), Fix::None)
    } else {
        check(Level::Fail, "Data root is not writable", root.display().to_string(), Fix::Note(String::from("Choose another env root in Settings, or give your user write access to this folder.")))
    });
    match platform::free_space(root) {
        Some(free) => {
            let gb = free as f64 / 1024.0 / 1024.0 / 1024.0;
            let level = if gb < 0.5 { Level::Fail } else if gb < 2.0 { Level::Warn } else { Level::Pass };
            out.push(check(level, format!("{gb:.1} GB free on the data root's drive"), "Engines unpack to several hundred MB; databases grow.", if level == Level::Pass { Fix::None } else { Fix::Note(String::from("Free some disk space, or move the env root in Settings.")) }));
        }
        None => out.push(check(Level::Info, "Free disk space unknown", "The OS did not report it.", Fix::None)),
    }
    out
}

#[cfg(windows)]
fn powershell_lines(script: &str) -> Vec<String> {
    let mut cmd = std::process::Command::new("powershell");
    platform::run_hidden(&mut cmd).args(["-NoProfile", "-NonInteractive", "-Command", &format!("[Console]::OutputEncoding = [Text.Encoding]::UTF8; {script}")]);
    cmd.stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).lines().map(|l| l.trim_end().to_string()).collect())
        .unwrap_or_default()
}

/// (machine entries, user entries) on Windows; the process PATH elsewhere (no machine part).
fn effective_path() -> (Vec<PathBuf>, usize) {
    #[cfg(windows)]
    {
        let lines = powershell_lines("'m=' + [Environment]::GetEnvironmentVariable('Path','Machine'); 'u=' + [Environment]::GetEnvironmentVariable('Path','User')");
        let split = |prefix: &str| -> Vec<PathBuf> {
            lines.iter().find_map(|l| l.strip_prefix(prefix)).unwrap_or("").split(';').map(str::trim).filter(|s| !s.is_empty()).map(PathBuf::from).collect()
        };
        let machine = split("m=");
        let len = machine.len();
        let mut all = machine;
        all.extend(split("u="));
        (all, len)
    }
    #[cfg(not(windows))]
    {
        (std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).collect(), 0)
    }
}

/// `reg query` text of the VC++ x64 runtime key -> its version when installed.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn vc_version(reg: &str) -> Option<String> {
    let installed = reg.lines().any(|l| l.split_whitespace().collect::<Vec<_>>() == ["Installed", "REG_DWORD", "0x1"]);
    let version = reg.lines().find_map(|l| {
        let cols: Vec<&str> = l.split_whitespace().collect();
        (cols.len() == 3 && cols[0] == "Version").then(|| cols[2].trim_start_matches('v').to_string())
    });
    installed.then_some(version).flatten()
}

fn platform_checks(root: &Path) -> Vec<Check> {
    #[cfg(windows)]
    {
        let mut out = Vec::new();
        let reg = std::process::Command::new("reg")
            .args(["query", r"HKLM\SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\x64"])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default();
        let system32 = PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into())).join("System32");
        let missing: Vec<&str> = ["vcruntime140.dll", "vcruntime140_1.dll", "msvcp140.dll"].into_iter().filter(|d| !system32.join(d).is_file()).collect();
        let open = Fix::Open("Open download page", VC_REDIST_URL.to_string());
        out.push(match (vc_version(&reg), missing.is_empty()) {
            (Some(v), true) => check(Level::Pass, format!("Microsoft Visual C++ 2015–2022 runtime {v} (x64)"), "PHP and Apache builds need it.", Fix::None),
            (None, true) => check(Level::Warn, "Visual C++ runtime DLLs present, but the x64 redistributable is not registered", "Newer PHP/Apache builds may need a newer runtime than the DLLs there.", open),
            (_, false) => check(Level::Fail, "Microsoft Visual C++ 2015–2022 runtime (x64) is missing", format!("Not in System32: {}. PHP and Apache will not start.", missing.join(", ")), open),
        });
        let lines = powershell_lines(
            "try { $s = Get-MpComputerStatus -ErrorAction Stop; 'rt=' + $s.RealTimeProtectionEnabled } catch { 'rt=unknown' }; \
             try { foreach ($e in (Get-MpPreference -ErrorAction Stop).ExclusionPath) { 'ex=' + $e } } catch { 'ex=N/A' }",
        );
        let rt = lines.iter().find_map(|l| l.strip_prefix("rt=")).unwrap_or("unknown").to_lowercase();
        let excl: Vec<&str> = lines.iter().filter_map(|l| l.strip_prefix("ex=")).collect();
        let readable = !excl.iter().any(|e| e.starts_with("N/A"));
        let covered = excl.iter().any(|e| !e.starts_with("N/A") && (same_dir(Path::new(e), root) || under(root, Path::new(e))));
        let command = format!("Add-MpPreference -ExclusionPath \"{}\"", root.display());
        out.push(match (rt.as_str(), readable, covered) {
            ("false", _, _) => check(Level::Pass, "Windows Defender real-time scanning is off", "If another antivirus is active, exclude the data root there; scanning slows PHP and Composer down.", Fix::None),
            ("true", true, true) => check(Level::Pass, "Data root is excluded from Defender scanning", root.display().to_string(), Fix::None),
            ("true", true, false) => check(Level::Warn, "Defender scans the data root in real time", "PHP, Composer and MySQL get much slower (e.g. `php artisan` taking seconds). glint never changes Defender; add an exclusion yourself in an administrator PowerShell:", Fix::Command(command)),
            ("true", false, _) => check(Level::Info, "Defender real-time scanning is on; exclusions need administrator rights to read", "If PHP or Composer feel slow, add an exclusion for the data root in an administrator PowerShell:", Fix::Command(command)),
            _ => check(Level::Info, "Windows Defender status unknown", "Another antivirus may be active; consider excluding the data root there.", Fix::None),
        });
        out
    }
    #[cfg(not(windows))]
    {
        let _ = root;
        Vec::new()
    }
}

pub fn run(input: Input) -> Vec<Check> {
    let mut out = Vec::new();
    if let Some(pid) = input.other_instance {
        out.push(check(
            Level::Warn,
            format!("Another glint (PID {pid}) manages this data root"),
            "This window does not adopt or stop that window's services. Close one of them.",
            Fix::None,
        ));
    } else {
        out.push(check(Level::Pass, "This window manages the data root", format!("Lock: {}", input.root.join("glint.lock").display()), Fix::None));
    }
    let listeners = osprobe::listeners();
    let procs = osprobe::processes();
    let pids = pid_files(&input.pid_dirs, &procs);
    let live: Vec<u32> = pids.iter().filter(|(_, _, alive)| *alive).map(|(_, pid, _)| *pid).collect();
    out.extend(port_checks(&input.ports, &listeners, &procs, &ours(&live, &input.apps, &procs)));
    out.extend(platform_checks(&input.root));
    match hosts::system_content() {
        Ok(content) => out.push(hosts_check(&content, &input.hosts)),
        Err(e) => out.push(check(Level::Warn, "Could not read the hosts file", e, Fix::None)),
    }
    let (path, machine) = effective_path();
    out.extend(path_checks(&path, machine, &input.shim_dir, cfg!(windows)));
    if input.rust {
        out.push(cargo_check(&path, &input.shim_dir, cfg!(windows)));
        #[cfg(windows)]
        out.push(msvc_check(msvc_install()));
    }
    let stale: Vec<PathBuf> = pids.iter().filter(|(_, _, alive)| !alive).map(|(p, _, _)| p.clone()).collect();
    if !stale.is_empty() {
        let names: Vec<String> = stale.iter().filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).collect();
        out.push(check(Level::Warn, format!("{} pid file(s) of stopped processes", stale.len()), names.join(", "), Fix::RemovePidFiles(stale)));
    }
    let orphans: Vec<&Proc> = procs
        .iter()
        .filter(|p| p.exe.as_ref().is_some_and(|e| under(e, &input.apps)))
        .filter(|p| SERVERS.contains(&stem(&p.name).as_str()))
        .filter(|p| !osprobe::descends_from(p.pid, &live, &procs))
        .collect();
    if orphans.is_empty() {
        out.push(check(Level::Pass, "No orphan glint processes", format!("{} tracked process(es) alive", live.len()), Fix::None));
    } else {
        let list: Vec<String> = orphans.iter().map(|p| format!("{} PID {}", p.name, p.pid)).collect();
        out.push(check(
            Level::Warn,
            format!("{} glint process(es) run without glint tracking them", orphans.len()),
            format!("{} — left over from a crash or another tool; they may hold ports.", list.join(", ")),
            Fix::Stop(orphans.iter().map(|p| p.pid).collect()),
        ));
    }
    out.extend(data_root_check(&input.root));
    out
}

// ---- page ---------------------------------------------------------------------------------

#[derive(Default)]
pub struct Doctor {
    rx: Option<Receiver<Vec<Check>>>,
    pub(super) checks: Vec<Check>,
    ran: bool,
    /// The result of the last fix, shown above the list.
    message: Option<(bool, String)>,
}

impl EnvState {
    pub(super) fn doctor_input(&self) -> Input {
        let mut ports: Vec<(String, u16, bool)> = Vec::new();
        for (engine, port) in engines::ports() {
            if port.key == PHP_BASE {
                continue;
            }
            let label = if port.label.starts_with(engine.label) { port.label.to_string() } else { format!("{} {}", engine.label, port.label) };
            ports.push((label, self.port(port.key), self.is_installed(engine.kind)));
        }
        for ver in self.pool_versions() {
            let installed = self.versions(Kind::Php).contains(&ver);
            for (i, port) in self.php_ports(&ver).into_iter().enumerate() {
                ports.push((format!("PHP {ver} FastCGI {i}"), port, installed));
            }
        }
        Input {
            root: self.paths.root.clone(),
            apps: self.paths.root.join("apps"),
            pid_dirs: vec![self.paths.logs(), super::siteprocs::pid_dir(&self.paths)],
            ports,
            shim_dir: self.shim_dir(),
            hosts: self.host_list(),
            other_instance: self.instance.other,
            rust: self.is_installed(Kind::Rust),
        }
    }

    pub(super) fn doctor_ran(&self) -> bool {
        self.doctor.ran
    }

    pub(super) fn doctor_busy(&self) -> bool {
        self.doctor.rx.is_some()
    }

    pub(super) fn run_doctor_again(&mut self) {
        self.doctor.message = None;
        self.run_doctor();
    }

    /// Takes the background run's result when it is there.
    pub(super) fn poll_doctor(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.doctor.rx {
            match rx.try_recv() {
                Ok(checks) => {
                    self.doctor.checks = checks;
                    self.doctor.rx = None;
                }
                Err(TryRecvError::Disconnected) => self.doctor.rx = None,
                Err(TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(200)),
            }
        }
    }

    pub(super) fn run_doctor(&mut self) {
        if self.doctor.rx.is_some() {
            return;
        }
        let input = self.doctor_input();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(run(input));
        });
        self.doctor.rx = Some(rx);
        self.doctor.ran = true;
    }

    /// The app-wide warning of a second glint on the same data root.
    pub fn instance_banner(&self, ui: &mut Ui, p: &Palette) {
        let Some(pid) = self.instance.other else { return };
        p.banner(p.warning_fill).show_glass(ui, p, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(format!(
                    "Another glint window (PID {pid}) manages {}. This window does not adopt or stop its services; close one of them.",
                    self.paths.root.display()
                ))
                .color(p.text)
                .size(11.0),
            );
        });
        ui.add_space(10.0);
    }

    pub fn show_doctor(&mut self, ui: &mut Ui, p: &Palette) {
        if !self.doctor.ran {
            self.run_doctor();
        }
        self.poll_doctor(ui.ctx());
        let busy = self.doctor.rx.is_some();
        let mut fix: Option<Fix> = None;
        let mut rerun = false;
        card(ui, p, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| card_title(ui, "Doctor", "Ports, runtime, hosts, PATH, processes and disk in one place", p));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if action_button(ui, if busy { "Checking…" } else { "Re-run" }, Icon::Refresh, true, p, !busy).clicked() {
                        rerun = true;
                    }
                    let fails = self.doctor.checks.iter().filter(|c| c.level == Level::Fail).count();
                    let warns = self.doctor.checks.iter().filter(|c| c.level == Level::Warn).count();
                    if !busy && !self.doctor.checks.is_empty() {
                        let summary = if fails + warns == 0 { String::from("All checks passed") } else { format!("{fails} failed, {warns} warnings") };
                        ui.label(RichText::new(summary).color(p.muted).size(11.0));
                    }
                });
            });
            if let Some((ok, text)) = &self.doctor.message {
                ui.add_space(6.0);
                ui.label(RichText::new(text).color(if *ok { p.success } else { p.danger }).size(11.0));
            }
            ui.add_space(8.0);
            if self.doctor.checks.is_empty() {
                ui.label(RichText::new("Running checks…").color(p.muted).size(11.0));
            }
            let count = self.doctor.checks.len();
            for (i, c) in problems_first(&self.doctor.checks).into_iter().enumerate() {
                ui.horizontal_top(|ui| {
                    let fill = match c.level {
                        Level::Pass => p.success_fill,
                        Level::Warn => p.warning_fill,
                        Level::Fail => p.danger_fill,
                        Level::Info => p.idle_fill,
                    };
                    ui.allocate_ui(egui::vec2(64.0, 24.0), |ui| badge(ui, c.level.label(), fill, p));
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&c.title).color(p.text).font(super::super::theme::bold(12.5)));
                        ui.add(egui::Label::new(RichText::new(&c.detail).color(p.muted).size(11.0)).wrap());
                        match &c.fix {
                            Fix::None => {}
                            Fix::Note(text) => {
                                ui.add(egui::Label::new(RichText::new(text).color(p.text).size(11.0)).wrap());
                            }
                            Fix::Command(text) => {
                                ui.horizontal(|ui| {
                                    let mut view = text.as_str();
                                    ui.add(egui::TextEdit::singleline(&mut view).font(egui::FontId::monospace(11.0)).desired_width((ui.available_width() - 110.0).max(200.0)));
                                    if ghost_button(ui, "Copy", Icon::Copy, p).clicked() {
                                        ui.ctx().copy_text(text.clone());
                                    }
                                });
                            }
                            other => {
                                let label = match other {
                                    Fix::Open(label, _) => *label,
                                    Fix::Hosts if cfg!(windows) => "Update hosts (UAC)",
                                    Fix::Hosts => "Update hosts (admin password)",
                                    Fix::ShimPath => "Add shims to PATH",
                                    Fix::Stop(_) => "Stop them",
                                    Fix::RemovePidFiles(_) => "Remove pid files",
                                    Fix::None | Fix::Note(_) | Fix::Command(_) => "",
                                };
                                if action_button(ui, label, Icon::Wrench, false, p, !busy).clicked() {
                                    fix = Some(other.clone());
                                }
                            }
                        }
                    });
                });
                if i + 1 < count {
                    ui.separator();
                }
            }
        });
        if let Some(fix) = fix {
            let result = self.apply_fix(fix);
            self.doctor.message = Some(match result {
                Ok(text) => (true, text),
                Err(e) => (false, e),
            });
            rerun = true;
        }
        if rerun {
            self.run_doctor();
        }
    }

    fn apply_fix(&mut self, fix: Fix) -> Result<String, String> {
        match fix {
            Fix::None | Fix::Note(_) | Fix::Command(_) => Ok(String::new()),
            Fix::Open(_, url) => open_path(Path::new(&url)).map(|_| format!("Opened {url}")),
            Fix::Hosts => self.sync_hosts().map(|_| String::from("hosts file updated")),
            Fix::ShimPath => {
                self.path_job(Some(true));
                Ok(String::from("Adding the shim folder to your user PATH; open a new terminal afterwards"))
            }
            Fix::Stop(pids) => {
                for pid in &pids {
                    osprobe::kill_tree(*pid);
                }
                Ok(format!("Stopped PID {}", pids.iter().map(u32::to_string).collect::<Vec<_>>().join(", ")))
            }
            Fix::RemovePidFiles(files) => {
                for file in &files {
                    fs::remove_file(file).map_err(|e| format!("Could not remove {}: {e}", file.display()))?;
                }
                Ok(format!("Removed {} pid file(s)", files.len()))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_lists_problems_first() {
        let rows: Vec<Check> = [(Level::Pass, "a"), (Level::Warn, "b"), (Level::Info, "c"), (Level::Fail, "d"), (Level::Warn, "e")].into_iter().map(|(level, title)| check(level, title, "", Fix::None)).collect();
        let titles: Vec<&str> = problems_first(&rows).into_iter().map(|c| c.title.as_str()).collect();
        assert_eq!(titles, ["d", "b", "e", "c", "a"]);
    }

    #[test]
    fn ports_name_the_owner() {
        let procs = osprobe::parse_process_lines("9064\t1\thttpd.exe\tD:\\laragon\\bin\\apache\\bin\\httpd.exe\n500\t1\thttpd.exe\tC:\\g\\apps\\apache-2.4\\bin\\httpd.exe\n501\t500\thttpd.exe\tC:\\g\\apps\\apache-2.4\\bin\\httpd.exe\n");
        let listeners = vec![(80, 9064), (8080, 501)];
        let ports = vec![(String::from("Apache HTTP"), 80, true), (String::from("Apache alt"), 8080, true), (String::from("Redis"), 1, false)];
        let apps = PathBuf::from("C:/g/apps");
        let ours = |pid: u32| osprobe::descends_from(pid, &[500], &procs) || procs.iter().any(|p| p.pid == pid && p.exe.as_ref().is_some_and(|e| under(e, &apps)));
        let rows = port_checks(&ports, &listeners, &procs, &ours);
        let fail = rows.iter().find(|c| c.level == Level::Fail).expect("a fail row");
        assert!(fail.title.contains("Port 80") && fail.title.contains("httpd.exe PID 9064") && fail.title.contains("laragon"), "{fail:?}");
        let pass = &rows[0];
        assert_eq!(pass.level, Level::Pass);
        assert!(pass.detail.contains("8080 glint"), "{pass:?}");
        assert_eq!(rows.len(), 2, "{rows:?}");
    }

    #[test]
    fn path_order() {
        let dir = std::env::temp_dir().join(format!("glint-doctor-path-{}", std::process::id()));
        let (laragon, shims) = (dir.join("laragon"), dir.join("shims"));
        fs::create_dir_all(&laragon).unwrap();
        fs::create_dir_all(&shims).unwrap();
        fs::write(laragon.join(if cfg!(windows) { "php.exe" } else { "php" }), "").unwrap();
        fs::write(shims.join(if cfg!(windows) { "php.cmd" } else { "php" }), "").unwrap();
        fs::write(shims.join(if cfg!(windows) { "composer.cmd" } else { "composer" }), "").unwrap();
        let rows = path_checks(&[laragon.clone(), shims.clone()], 1, &shims, cfg!(windows));
        assert_eq!(rows[0].level, Level::Warn);
        assert!(rows[0].title.contains("laragon") && rows[0].detail.contains("machine"), "{rows:?}");
        assert!(matches!(&rows[0].fix, Fix::Note(t) if t.contains("shims")));
        assert_eq!(rows[1].level, Level::Pass, "{rows:?}");
        let rows = path_checks(&[shims.clone(), laragon.clone()], 0, &shims, cfg!(windows));
        assert!(rows.iter().all(|c| c.level == Level::Pass), "{rows:?}");
        let rows = path_checks(&[laragon.clone()], 0, &shims, cfg!(windows));
        assert_eq!(rows[0].fix, Fix::ShimPath);
        // The user's own rustup (`~/.cargo/bin`) next to glint's cargo shim: reported, in order.
        let own = dir.join("dot-cargo-bin");
        fs::create_dir_all(&own).unwrap();
        fs::write(own.join(if cfg!(windows) { "cargo.exe" } else { "cargo" }), "").unwrap();
        fs::write(shims.join(if cfg!(windows) { "cargo.cmd" } else { "cargo" }), "").unwrap();
        let row = cargo_check(&[shims.clone(), own.clone()], &shims, cfg!(windows));
        assert_eq!(row.level, Level::Info, "{row:?}");
        assert!(row.detail.contains("1. ") && row.detail.contains("2. ") && row.detail.contains("dot-cargo-bin"), "{row:?}");
        let row = cargo_check(&[own.clone(), shims.clone()], &shims, cfg!(windows));
        assert!(row.level == Level::Warn && row.title.contains("dot-cargo-bin") && matches!(row.fix, Fix::Note(_)), "{row:?}");
        assert_eq!(cargo_check(&[laragon.clone()], &shims, cfg!(windows)).level, Level::Info);
        assert_eq!(msvc_check(None).level, Level::Warn);
        assert!(matches!(msvc_check(None).fix, Fix::Open(_, url) if url.contains("visual-cpp-build-tools")));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn hosts_rows() {
        let block = "127.0.0.1 localhost\n# glint-begin\n127.0.0.1 a.test\n# glint-end\n";
        assert_eq!(hosts_check(block, &[String::from("a.test")]).level, Level::Pass);
        let missing = hosts_check(block, &[String::from("a.test"), String::from("b.test")]);
        assert_eq!((missing.level, missing.fix.clone()), (Level::Fail, Fix::Hosts));
        assert!(missing.detail.contains("missing: b.test"), "{missing:?}");
        let removed = hosts_check("127.0.0.1 localhost\n", &[String::from("a.test")]);
        assert_eq!(removed.level, Level::Fail);
    }

    #[test]
    fn vc_registry() {
        let reg = "\nHKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\VisualStudio\\14.0\\VC\\Runtimes\\x64\n    Version    REG_SZ    v14.50.35719.00\n    Installed    REG_DWORD    0x1\n";
        assert_eq!(vc_version(reg).as_deref(), Some("14.50.35719.00"));
        assert_eq!(vc_version(&reg.replace("0x1", "0x0")), None);
        assert_eq!(vc_version(""), None);
    }

    #[test]
    fn lock_second_instance() {
        let root = std::env::temp_dir().join(format!("glint-lock-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let first = Instance::acquire(&root);
        assert_eq!(first.other, None);
        // The same process again (stands for a restart): a lock of our own PID is ours.
        let again = Instance::acquire(&root);
        assert_eq!(again.other, None);
        drop(again);
        fs::write(root.join("glint.lock"), std::process::id().to_string()).unwrap();
        // Another process (a made-up PID) starting while this live glint holds the lock.
        let second = Instance::acquire_as(&root, 4_000_000_001);
        assert_eq!(second.other, Some(std::process::id()));
        drop(second);
        assert!(root.join("glint.lock").is_file(), "the second instance must not delete the first one's lock");
        // A dead PID is stale: the lock is taken over.
        fs::write(root.join("glint.lock"), "4000000002").unwrap();
        let third = Instance::acquire(&root);
        assert_eq!(third.other, None);
        drop(third);
        assert!(!root.join("glint.lock").exists());
        drop(first);
        let _ = fs::remove_dir_all(root);
    }

    /// `glint env` neither creates nor removes the lock, whoever holds it.
    #[test]
    fn observe_leaves_the_lock_alone() {
        let root = std::env::temp_dir().join(format!("glint-observe-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        drop(Instance::observe(&root));
        assert!(!root.join("glint.lock").exists());
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("glint.lock"), std::process::id().to_string()).unwrap();
        drop(Instance::observe(&root));
        assert!(root.join("glint.lock").is_file());
        let _ = fs::remove_dir_all(root);
    }

    const DOCTOR_PORTS: [(&str, u16); 3] = [("apache_http", 18281), ("apache_https", 18643), ("php_port_base", 31000)];

    /// The Doctor on a running scratch stack: glint's own ports pass, a port held by another
    /// program names it, a stale pid file is found; a second glint process on the same root
    /// sees the lock and leaves the running Apache alone.
    #[test]
    #[ignore]
    fn real_doctor() {
        use super::super::scratch;
        use super::super::sites::{Site, Web};
        let (mut env, _) = scratch::env("doctor", &DOCTOR_PORTS, &[Kind::Php, Kind::Apache]);
        let dir = scratch::root("doctor").join("site");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("index.php"), "<?php echo 'doctor ok';").unwrap();
        let php = env.active(Kind::Php).unwrap();
        env.sites = vec![Site { host: String::from("doc.test"), root: dir, php, ssl: false, web: Web::Apache, proxy: None, worker: false }];
        env.start_web().unwrap();
        let http = DOCTOR_PORTS[0].1;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while !super::super::super::services::port_open(http) {
            assert!(std::time::Instant::now() < deadline, "apache port");
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        let ghost = env.paths.logs().join("ghost.pid");
        fs::write(&ghost, "4000000003").unwrap();
        // A port some other program holds on this machine (Laragon's Apache, the user's MySQL...).
        let foreign = osprobe::listeners().into_iter().find(|(port, pid)| {
            osprobe::processes().iter().any(|p| p.pid == *pid && p.exe.as_ref().is_some_and(|e| !under(e, &env.paths.root)))
                && *port != http
        });
        let mut input = env.doctor_input();
        if let Some((port, _)) = foreign {
            input.ports.push((String::from("borrowed"), port, true));
        }
        let started = std::time::Instant::now();
        let checks = run(input);
        println!("Doctor ran in {} ms:", started.elapsed().as_millis());
        for c in &checks {
            println!("  [{}] {} | {} | {:?}", c.level.label(), c.title, c.detail, c.fix);
        }
        let pass = checks.iter().find(|c| c.title.contains("ports free or used by glint")).expect("port summary");
        assert!(pass.detail.contains(&format!("{http} glint")), "{pass:?}");
        if let Some((port, pid)) = foreign {
            let row = checks.iter().find(|c| c.title.starts_with(&format!("Port {port} ")));
            assert!(row.is_some_and(|c| c.level == Level::Fail && c.title.contains(&format!("PID {pid}"))), "{row:?}");
        }
        assert!(checks.iter().any(|c| matches!(&c.fix, Fix::RemovePidFiles(f) if f.contains(&ghost))), "stale pid file");
        assert!(checks.iter().any(|c| c.title == "No orphan glint processes"), "orphans");
        assert!(checks.iter().any(|c| c.title == "This window manages the data root"));
        assert_eq!(env.apply_fix(Fix::RemovePidFiles(vec![ghost.clone()])).map(|_| ghost.exists()), Ok(false));

        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "ui::env::doctor::tests::real_second_instance_child", "--nocapture"])
            .env("GLINT_DOCTOR_PARENT", std::process::id().to_string())
            .output()
            .unwrap();
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        println!("second process: {}", text.lines().filter(|l| l.contains("child")).collect::<Vec<_>>().join(" | "));
        assert!(out.status.success() && text.contains("child ok"), "{text}");
        assert!(env.sup.is_running("apache") && super::super::super::services::port_open(http), "the second instance stopped Apache");
        assert_eq!(scratch::status("doc.test", http, "/"), "200");
        env.stop_stack();
    }

    /// Run by `real_doctor` as a second process on the same data root.
    #[test]
    #[ignore]
    fn real_second_instance_child() {
        use super::super::scratch;
        let Some(parent) = std::env::var("GLINT_DOCTOR_PARENT").ok().and_then(|v| v.parse::<u32>().ok()) else { return };
        let (env, _) = scratch::env("doctor", &DOCTOR_PORTS, &[]);
        assert_eq!(env.instance.other, Some(parent));
        assert!(!env.sup.is_running("apache") && !env.stack_running(), "must not adopt the first instance's services");
        let checks = run(env.doctor_input());
        let row = checks.iter().find(|c| c.title.starts_with("Another glint")).expect("instance row");
        println!("child row: {}", row.title);
        drop(env);
        println!("child ok: dropped without stopping anything");
    }
}