//! Per-user install, no administrator rights. A glint started from anywhere but the install
//! folder (an unzipped download) opens this setup window first: Install, or Update the copy
//! already installed, then the installed copy starts. Settings has Uninstall.
//!
//! - Windows: `%LOCALAPPDATA%\Programs\glint\glint.exe` and a Start menu shortcut (`--ui`).
//! - Linux: `~/.local/bin/glint` and `~/.local/share/applications/glint.desktop`.
//! - macOS: `~/Applications/glint.app`, whose launcher starts glint with `--ui`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use eframe::egui::{self, Frame, RichText, Ui};

use super::config::Settings;
use super::env::{platform, EnvPaths, Instance};
use super::icons::Icon;
use super::theme::{self, Palette};
use super::{action_button, badge, card, card_title, ghost_button, kv, login, update};

/// Set by "Run without installing": that glint (and what it starts) skips the setup window.
const SKIP_ENV: &str = "GLINT_SKIP_INSTALLER";
const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Shipped beside glint.exe in the Windows zip; copied along on Windows.
const EXTRAS: [&str; 3] = ["LICENSE.txt", "OFL-Nunito.txt", "CHANGELOG.md"];
/// The macOS bundle's executable: a script that starts glint with `--ui`.
const MAC_LAUNCHER: &str = "glint-ui";

/// Where the installed glint lives. Building one touches nothing.
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub exe: PathBuf,
    /// Start menu shortcut (Windows) or app menu entry (Linux).
    menu: Option<PathBuf>,
    /// Linux: the menu entry's icon.
    icon: Option<PathBuf>,
    /// macOS: `glint.app`, removed whole on uninstall.
    bundle: Option<PathBuf>,
}

impl Layout {
    /// `os` as `std::env::consts::OS`; `var` reads an environment variable.
    pub fn new(os: &str, var: impl Fn(&str) -> Option<PathBuf>) -> Option<Self> {
        let var = |key: &str| var(key).filter(|v| !v.as_os_str().is_empty());
        let join = |base: PathBuf, parts: &[&str]| parts.iter().fold(base, |path, part| path.join(part));
        Some(match os {
            "windows" => Self {
                exe: join(var("LOCALAPPDATA")?, &["Programs", "glint", "glint.exe"]),
                menu: Some(join(var("APPDATA")?, &["Microsoft", "Windows", "Start Menu", "Programs", "glint.lnk"])),
                icon: None,
                bundle: None,
            },
            "macos" => {
                let bundle = join(var("HOME")?, &["Applications", "glint.app"]);
                Self { exe: join(bundle.clone(), &["Contents", "MacOS", "glint"]), menu: None, icon: None, bundle: Some(bundle) }
            }
            _ => {
                let home = var("HOME")?;
                let data = var("XDG_DATA_HOME").unwrap_or_else(|| join(home.clone(), &[".local", "share"]));
                Self {
                    exe: join(home, &[".local", "bin", "glint"]),
                    menu: Some(join(data.clone(), &["applications", "glint.desktop"])),
                    icon: Some(join(data, &["icons", "hicolor", "256x256", "apps", "glint.png"])),
                    bundle: None,
                }
            }
        })
    }

    pub fn system() -> Option<Self> {
        Self::new(std::env::consts::OS, |key| std::env::var_os(key).map(PathBuf::from))
    }

    /// This glint is the installed copy.
    pub fn is_current(&self) -> bool {
        let canon = |path: &Path| fs::canonicalize(path).ok();
        platform::self_exe().ok().and_then(|me| canon(&me)).is_some_and(|me| Some(me) == canon(&self.exe))
    }

    fn dir(&self) -> &Path {
        self.exe.parent().unwrap_or(Path::new(""))
    }

    /// What the user sees as the install location.
    fn folder(&self) -> &Path {
        self.bundle.as_deref().unwrap_or(self.dir())
    }
}

/// The install to offer at start: None for the installed copy itself, a debug build, after
/// "Run without installing", or when the OS gives no home folder.
pub fn offer() -> Option<Layout> {
    if cfg!(debug_assertions) || std::env::var_os(SKIP_ENV).is_some() {
        return None;
    }
    Layout::system().filter(|layout| !layout.is_current())
}

/// Copies `source` (on Windows also the files beside it) into place and writes the menu entry
/// files. An installed copy is swapped as a self-update swaps, restored on failure. The Windows
/// shortcuts are made separately.
fn install_files(layout: &Layout, source: &Path, os: &str) -> Result<(), String> {
    let dir = layout.dir();
    fs::create_dir_all(dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    if layout.exe.exists() {
        update::swap(&layout.exe, source)?;
    } else {
        // A link whose target is gone (an older `ln -s` setup): the copy would write through it.
        let _ = fs::remove_file(&layout.exe);
        fs::copy(source, &layout.exe).map_err(|e| format!("Could not copy glint to {}: {e}", layout.exe.display()))?;
        platform::make_executable(&layout.exe);
    }
    // Still in use (a `glint env` shim call): the installed copy removes it when it starts.
    let _ = fs::remove_file(update::old_path(&layout.exe));
    if os == "windows" {
        let from = source.parent().unwrap_or(Path::new(""));
        for name in EXTRAS.iter().filter(|name| from.join(name).is_file()) {
            let _ = fs::copy(from.join(name), dir.join(name));
        }
    }
    if let Some(bundle) = &layout.bundle {
        let contents = bundle.join("Contents");
        write(&contents.join("Info.plist"), info_plist(VERSION).as_bytes())?;
        let launcher = contents.join("MacOS").join(MAC_LAUNCHER);
        write(&launcher, b"#!/bin/sh\nexec \"$(dirname \"$0\")/glint\" --ui \"$@\"\n")?;
        platform::make_executable(&launcher);
    }
    if let (Some(menu), Some(icon)) = (&layout.menu, &layout.icon) {
        write(icon, include_bytes!("../../assets/logo-256.png"))?;
        write(menu, desktop_entry(&layout.exe, icon).as_bytes())?;
    }
    Ok(())
}

/// Removes what `install_files` wrote, never the data root, config, engines or sites. A file
/// in use stays (on Windows the running exe; `uninstall` deletes it after glint exits).
fn remove_files(layout: &Layout, os: &str) {
    let gone = |path: &Path| drop(fs::remove_file(path));
    for path in [Some(&layout.exe), layout.menu.as_ref(), layout.icon.as_ref()].into_iter().flatten() {
        gone(path);
    }
    gone(&update::old_path(&layout.exe));
    if os == "windows" {
        EXTRAS.iter().for_each(|name| gone(&layout.dir().join(name)));
        // Only when empty: anything the user put there stays.
        let _ = fs::remove_dir(layout.dir());
    }
    if let Some(bundle) = &layout.bundle {
        let _ = fs::remove_dir_all(bundle);
    }
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    }
    fs::write(path, bytes).map_err(|e| format!("Could not write {}: {e}", path.display()))
}

fn desktop_entry(exe: &Path, icon: &Path) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=glint\nComment=Local dev stack\nExec={} --ui\nIcon={}\nTerminal=false\nCategories=Development;\nStartupWMClass=glint\n",
        login::desktop_exec(exe),
        icon.display()
    )
}

fn info_plist(version: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n\
         \t<key>CFBundleExecutable</key>\n\t<string>{MAC_LAUNCHER}</string>\n\
         \t<key>CFBundleIdentifier</key>\n\t<string>{}</string>\n\
         \t<key>CFBundleName</key>\n\t<string>glint</string>\n\
         \t<key>CFBundlePackageType</key>\n\t<string>APPL</string>\n\
         \t<key>CFBundleShortVersionString</key>\n\t<string>{version}</string>\n\
         \t<key>NSHighResolutionCapable</key>\n\t<true/>\n\
         </dict>\n</plist>\n",
        login::LAUNCH_AGENT_ID
    )
}

/// A PowerShell single-quoted string; PowerShell also ends one at a typographic quote.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn ps(path: &Path) -> String {
    let mut out = String::from("'");
    for c in path.display().to_string().chars() {
        if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') {
            out.push(c);
        }
        out.push(c);
    }
    out.push('\'');
    out
}

/// Writes the Start menu shortcut, and the Desktop one (wherever Windows keeps the Desktop).
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn shortcut_script(exe: &Path, menu: &Path, desktop: bool) -> String {
    let dir = exe.parent().unwrap_or(Path::new(""));
    let mut script = format!(
        "$ErrorActionPreference = 'Stop'; $w = New-Object -ComObject WScript.Shell; \
         function L($p) {{ $s = $w.CreateShortcut($p); $s.TargetPath = {}; $s.Arguments = '--ui'; $s.WorkingDirectory = {}; $s.Description = 'glint'; $s.Save() }}; L {}",
        ps(exe),
        ps(dir),
        ps(menu)
    );
    if desktop {
        script.push_str("; L (Join-Path ([Environment]::GetFolderPath('Desktop')) 'glint.lnk')");
    }
    script
}

/// After glint `pid` exits: deletes its exe and the then-empty folder, and a Desktop shortcut
/// that points at it.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn cleanup_script(exe: &Path, pid: u32) -> String {
    let dir = exe.parent().unwrap_or(Path::new(""));
    format!(
        "$d = Join-Path ([Environment]::GetFolderPath('Desktop')) 'glint.lnk'; \
         if ((Test-Path -LiteralPath $d) -and (New-Object -ComObject WScript.Shell).CreateShortcut($d).TargetPath -eq {exe}) {{ Remove-Item -LiteralPath $d -Force }}; \
         Wait-Process -Id {pid} -Timeout 60 -ErrorAction SilentlyContinue; \
         Remove-Item -LiteralPath {exe} -Force -ErrorAction SilentlyContinue; \
         try {{ [IO.Directory]::Delete({dir}) }} catch {{}}",
        exe = ps(exe),
        dir = ps(dir)
    )
}

#[cfg(windows)]
fn powershell(script: &str) -> Command {
    let mut cmd = Command::new("powershell");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", script]).stdin(Stdio::null());
    platform::run_hidden(&mut cmd);
    cmd
}

fn install(layout: &Layout, source: &Path, desktop: bool) -> Result<(), String> {
    install_files(layout, source, std::env::consts::OS)?;
    #[cfg(windows)]
    if let Some(menu) = &layout.menu {
        if let Some(dir) = menu.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let out = powershell(&shortcut_script(&layout.exe, menu, desktop))
            .output()
            .map_err(|e| format!("glint was copied, but PowerShell could not start for the shortcuts: {e}"))?;
        if !out.status.success() {
            return Err(format!("glint was copied, but the shortcuts failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
    }
    #[cfg(not(windows))]
    let _ = desktop;
    // A login entry (if any) starts the installed copy from now on.
    login::Login::system().refresh(&layout.exe);
    Ok(())
}

/// Settings > Uninstall, from the installed copy: removes the login entry, shortcuts and
/// installed files. The caller then quits; on Windows a hidden PowerShell deletes the exe after.
pub fn uninstall(layout: &Layout) -> Result<(), String> {
    login::Login::system().set(false, &layout.exe)?;
    remove_files(layout, std::env::consts::OS);
    #[cfg(windows)]
    powershell(&cleanup_script(&layout.exe, std::process::id()))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Shortcuts removed, but {} could not be scheduled for deletion: {e}", layout.exe.display()))?;
    Ok(())
}

/// `glint --version` of the installed copy; None for a glint older than that flag.
fn installed_version(exe: &Path) -> Option<String> {
    let mut cmd = Command::new(exe);
    cmd.arg("--version").stdin(Stdio::null()).stderr(Stdio::null());
    let out = platform::run_hidden(&mut cmd).output().ok()?;
    version_line(&String::from_utf8_lossy(&out.stdout))
}

fn version_line(text: &str) -> Option<String> {
    let version = text.trim().strip_prefix("glint ")?;
    update::parse_version(version).map(|_| version.to_string())
}

/// Heading and button for what is installed (`Some(version)` when the installed copy told it).
/// `open`: the installed copy is this version or newer, so the button only opens it.
fn heading(installed: &Option<Option<String>>) -> (String, &'static str, bool) {
    match installed {
        None => (format!("Install glint {VERSION}"), "Install", false),
        Some(Some(old)) if !update::is_newer(VERSION, old) => (format!("glint {old} is already installed"), "Open installed glint", true),
        Some(Some(old)) => (format!("Update glint {old} → {VERSION}"), "Update", false),
        Some(None) => (format!("Update the installed glint to {VERSION}"), "Update", false),
    }
}

/// Starts `exe --ui`; `skip`: that glint does not show the setup window again.
fn launch(exe: &Path, skip: bool) -> Result<(), String> {
    let mut cmd = Command::new(exe);
    cmd.arg("--ui").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    if skip {
        cmd.env(SKIP_ENV, "1");
    }
    platform::run_hidden(&mut cmd).spawn().map(drop).map_err(|e| format!("Could not start {}: {e}", exe.display()))
}

struct Setup {
    layout: Layout,
    source: PathBuf,
    root: PathBuf,
    palette: Palette,
    /// The installed copy exists, with its version when it can tell.
    installed: Option<Option<String>>,
    /// Another glint window (any copy) manages the data root.
    running: Option<u32>,
    desktop: bool,
    job: Option<Receiver<Result<(), String>>>,
    error: Option<String>,
}

impl Setup {
    fn refresh(&mut self) {
        self.installed = self.layout.exe.is_file().then(|| installed_version(&self.layout.exe));
        self.running = Instance::observe(&self.root).other;
    }

    fn start(&mut self) {
        self.refresh();
        if self.running.is_some() {
            return;
        }
        self.error = None;
        let (tx, rx) = mpsc::channel();
        let (layout, source, desktop) = (self.layout.clone(), self.source.clone(), self.desktop);
        std::thread::spawn(move || drop(tx.send(install(&layout, &source, desktop))));
        self.job = Some(rx);
    }

    /// Closes the window once the other glint started.
    fn hand_over(&mut self, ctx: &egui::Context, started: Result<(), String>) {
        match started {
            Ok(()) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Err(e) => self.error = Some(e),
        }
    }
}

/// The setup window; it closes after starting the installed (or this) glint.
pub fn run(layout: Layout, settings: &Settings) -> Result<(), String> {
    let mut setup = Setup {
        layout,
        source: platform::self_exe()?,
        root: EnvPaths::new(&settings.env_root).root,
        palette: Palette::from_settings(settings),
        installed: None,
        running: None,
        desktop: false,
        job: None,
        error: None,
    };
    setup.refresh();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([560.0, 440.0])
            .with_min_inner_size([460.0, 380.0])
            .with_app_id("glint")
            .with_title("glint setup")
            .with_icon(std::sync::Arc::new(super::window_icon())),
        ..Default::default()
    };
    let settings = settings.clone();
    eframe::run_native(
        "glint setup",
        options,
        Box::new(move |cc| {
            theme::install_fonts(&cc.egui_ctx);
            theme::apply(&cc.egui_ctx, &settings);
            Ok(Box::new(setup))
        }),
    )
    .map_err(|e| e.to_string())
}

impl eframe::App for Setup {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if let Some(rx) = &self.job {
            match rx.try_recv() {
                Ok(result) => {
                    self.job = None;
                    let started = result.and_then(|()| launch(&self.layout.exe, false));
                    self.hand_over(&ctx, started);
                }
                Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(100)),
                Err(TryRecvError::Disconnected) => {
                    self.job = None;
                    self.error = Some(String::from("The install stopped unexpectedly."));
                }
            }
        }
        let p = self.palette;
        let (title, button, open) = heading(&self.installed);
        egui::CentralPanel::default().frame(Frame::new().fill(p.bg).inner_margin(24)).show(ui, |ui| {
            card(ui, &p, |ui| {
                ui.set_width(ui.available_width());
                card_title(ui, &title, "For this user only; no administrator rights needed", &p);
                ui.add_space(12.0);
                kv(ui, "Install folder", &self.layout.folder().display().to_string(), &p);
                ui.add_space(6.0);
                kv(ui, "Running from", &self.source.display().to_string(), &p);
                ui.add_space(10.0);
                if !open {
                    let note = match std::env::consts::OS {
                        "windows" => "Adds glint to the Start menu.",
                        "macos" => "Adds glint.app to the Applications folder in your home folder.",
                        _ => "Adds glint to the app menu.",
                    };
                    ui.label(RichText::new(note).color(p.faint).size(10.5));
                    if cfg!(windows) {
                        ui.checkbox(&mut self.desktop, "Desktop shortcut");
                    }
                    if let Some(pid) = self.running {
                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            badge(ui, "Running", p.warning_fill, &p);
                            ui.label(
                                RichText::new(format!(
                                    "glint is running (process {pid}). Quit it first (tray icon > Quit, or Ctrl+Q in its window), then press Check again."
                                ))
                                .color(p.text)
                                .size(11.0),
                            );
                        });
                        if ghost_button(ui, "Check again", Icon::Refresh, &p).clicked() {
                            self.refresh();
                        }
                    }
                }
                if let Some(e) = &self.error {
                    ui.add_space(6.0);
                    ui.add(egui::Label::new(RichText::new(e).color(p.danger).size(11.0)).wrap());
                }
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    let busy = self.job.is_some();
                    let icon = if open { Icon::External } else { Icon::Download };
                    if action_button(ui, button, icon, true, &p, !busy && (open || self.running.is_none())).clicked() {
                        if open {
                            let started = launch(&self.layout.exe, false);
                            self.hand_over(&ctx, started);
                        } else {
                            self.start();
                        }
                    }
                    if busy {
                        ui.spinner();
                        ui.label(RichText::new("Installing…").color(p.muted).size(11.0));
                    }
                });
                ui.add_space(10.0);
                if self.job.is_none() && ui.link(RichText::new("Run without installing").size(11.0)).clicked() {
                    let started = launch(&self.source, true);
                    self.hand_over(&ctx, started);
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("glint-install-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn vars(pairs: &[(&str, &Path)]) -> impl Fn(&str) -> Option<PathBuf> {
        let pairs: Vec<(String, PathBuf)> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_path_buf())).collect();
        move |key| pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
    }

    #[test]
    fn layouts() {
        let (local, roaming, home) = (Path::new("L"), Path::new("R"), Path::new("H"));
        let win = Layout::new("windows", vars(&[("LOCALAPPDATA", local), ("APPDATA", roaming)])).unwrap();
        assert_eq!(win.exe, local.join("Programs").join("glint").join("glint.exe"));
        assert_eq!(win.menu.as_deref(), Some(&*roaming.join("Microsoft").join("Windows").join("Start Menu").join("Programs").join("glint.lnk")));
        assert_eq!(win.folder(), local.join("Programs").join("glint"));
        assert!(Layout::new("windows", vars(&[("LOCALAPPDATA", local)])).is_none());

        let mac = Layout::new("macos", vars(&[("HOME", home)])).unwrap();
        assert_eq!(mac.folder(), home.join("Applications").join("glint.app"));
        assert_eq!(mac.exe, home.join("Applications").join("glint.app").join("Contents").join("MacOS").join("glint"));

        let linux = Layout::new("linux", vars(&[("HOME", home), ("XDG_DATA_HOME", Path::new(""))])).unwrap();
        assert_eq!(linux.exe, home.join(".local").join("bin").join("glint"));
        let share = home.join(".local").join("share");
        assert_eq!(linux.menu, Some(share.join("applications").join("glint.desktop")));
        assert_eq!(linux.icon, Some(share.join("icons").join("hicolor").join("256x256").join("apps").join("glint.png")));
        let xdg = Layout::new("freebsd", vars(&[("HOME", home), ("XDG_DATA_HOME", Path::new("D"))])).unwrap();
        assert_eq!(xdg.menu, Some(Path::new("D").join("applications").join("glint.desktop")));
        assert!(Layout::new("linux", vars(&[])).is_none());
    }

    /// Install, update over it (swap), and uninstall, for each OS's layout, in a scratch home.
    #[test]
    fn install_update_uninstall() {
        for os in ["windows", "linux", "macos"] {
            let home = scratch(os);
            let download = home.join("Downloads");
            fs::create_dir_all(&download).unwrap();
            let source = download.join("glint-new");
            fs::write(&source, "v1").unwrap();
            fs::write(download.join("LICENSE.txt"), "gpl").unwrap();
            let layout = Layout::new(os, vars(&[("LOCALAPPDATA", &home), ("APPDATA", &home), ("HOME", &home)])).unwrap();
            // User data next to the install that must survive uninstall.
            let data = layout.dir().join("mine.txt");

            install_files(&layout, &source, os).unwrap();
            assert_eq!(fs::read_to_string(&layout.exe).unwrap(), "v1", "{os}");
            assert_eq!(layout.dir().join("LICENSE.txt").is_file(), os == "windows", "{os}");
            fs::write(&source, "v2").unwrap();
            fs::write(&data, "keep").unwrap();
            install_files(&layout, &source, os).unwrap();
            assert_eq!(fs::read_to_string(&layout.exe).unwrap(), "v2", "{os}");
            assert!(!update::old_path(&layout.exe).exists(), "{os}");
            match os {
                "macos" => {
                    let contents = layout.folder().join("Contents");
                    assert!(fs::read_to_string(contents.join("Info.plist")).unwrap().contains("<string>glint-ui</string>"));
                    assert!(fs::read_to_string(contents.join("MacOS").join(MAC_LAUNCHER)).unwrap().contains("/glint\" --ui"));
                }
                "linux" => {
                    let entry = fs::read_to_string(layout.menu.as_ref().unwrap()).unwrap();
                    assert!(entry.contains(&format!("Exec={} --ui\n", login::desktop_exec(&layout.exe))), "{entry}");
                    assert!(fs::metadata(layout.icon.as_ref().unwrap()).unwrap().len() > 1000);
                }
                _ => {}
            }

            remove_files(&layout, os);
            assert!(!layout.exe.exists() && !layout.dir().join("LICENSE.txt").exists(), "{os}");
            assert!(layout.menu.iter().chain(&layout.icon).all(|p| !p.exists()), "{os}");
            assert!(!layout.folder().join("Contents").exists(), "{os}");
            // macOS keeps user files out of the bundle, so only Windows and Linux have `data` left.
            assert_eq!(data.exists(), os != "macos", "{os}");
            assert!(source.is_file(), "{os}");
            let _ = fs::remove_dir_all(&home);
        }
    }

    /// An older setup left `~/.local/bin/glint` as a link to a build that is gone.
    #[cfg(unix)]
    #[test]
    fn install_replaces_a_dangling_link() {
        let home = scratch("link");
        let source = home.join("glint-new");
        fs::write(&source, "v1").unwrap();
        let layout = Layout::new("linux", vars(&[("HOME", &home)])).unwrap();
        fs::create_dir_all(layout.dir()).unwrap();
        std::os::unix::fs::symlink(home.join("gone").join("glint"), &layout.exe).unwrap();
        install_files(&layout, &source, "linux").unwrap();
        assert!(!layout.exe.is_symlink());
        assert_eq!(fs::read_to_string(&layout.exe).unwrap(), "v1");
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn powershell_scripts() {
        assert_eq!(ps(Path::new(r"C:\Users\O'Brien\x’y")), r"'C:\Users\O''Brien\x’’y'");
        // Joined here: only Windows splits a path at `\`, and this runs on every OS.
        let dir = Path::new(r"C:\Users\a\AppData\Local\Programs\glint");
        let exe = &dir.join("glint.exe");
        let menu = Path::new(r"C:\Start Menu\Programs\glint.lnk");
        let script = shortcut_script(exe, menu, false);
        assert!(script.contains(&format!("$s.TargetPath = {}; $s.Arguments = '--ui'", ps(exe))), "{script}");
        assert!(script.contains(r"$s.WorkingDirectory = 'C:\Users\a\AppData\Local\Programs\glint'"), "{script}");
        assert!(script.ends_with(r"L 'C:\Start Menu\Programs\glint.lnk'") && !script.contains("Desktop"));
        assert!(shortcut_script(exe, menu, true).ends_with("GetFolderPath('Desktop')) 'glint.lnk')"));
        let cleanup = cleanup_script(exe, 42);
        assert!(cleanup.contains("Wait-Process -Id 42 -Timeout 60"));
        assert!(cleanup.contains(&format!("Remove-Item -LiteralPath {} -Force", ps(exe))));
        assert!(cleanup.contains(r"[IO.Directory]::Delete('C:\Users\a\AppData\Local\Programs\glint')"));
        assert!(!cleanup.contains("-Recurse"));
    }

    /// The real PowerShell, in a scratch folder (the Desktop is only read: its shortcut targets
    /// another exe). The folder name has a quote PowerShell must not end the string at.
    #[cfg(windows)]
    #[test]
    fn powershell_shortcut_and_cleanup() {
        let dir = scratch("ps").join("O'Brien’s glint");
        fs::create_dir_all(&dir).unwrap();
        // Long form: the shortcut stores it so, while %TEMP% may be an 8.3 path.
        let dir = PathBuf::from(fs::canonicalize(&dir).unwrap().display().to_string().trim_start_matches(r"\\?\"));
        let (exe, lnk) = (dir.join("glint.exe"), dir.join("glint.lnk"));
        fs::write(&exe, "").unwrap();
        let out = powershell(&shortcut_script(&exe, &lnk, false)).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        // Compared inside PowerShell: its stdout code page may not hold the typographic quote.
        let read = format!("$s = (New-Object -ComObject WScript.Shell).CreateShortcut({}); $s.TargetPath -eq {} -and $s.Arguments -eq '--ui'", ps(&lnk), ps(&exe));
        let shown = powershell(&read).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&shown.stdout).trim(), "True");
        fs::remove_file(&lnk).unwrap();
        // A finished process: the wait returns at once.
        let pid = Command::new("cmd").args(["/c", "exit"]).spawn().unwrap();
        let id = pid.id();
        let _ = { pid }.wait();
        assert!(powershell(&cleanup_script(&exe, id)).status().unwrap().success());
        assert!(!dir.exists());
        let _ = fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn versions_and_headings() {
        assert_eq!(version_line("glint 0.13.0\n").as_deref(), Some("0.13.0"));
        assert_eq!(version_line("glint: unrecognized option '--version'"), None);
        assert_eq!(version_line(""), None);
        assert_eq!(heading(&None).1, "Install");
        assert_eq!(heading(&Some(None)).1, "Update");
        assert_eq!(heading(&Some(Some(String::from("0.1.0")))), (format!("Update glint 0.1.0 → {VERSION}"), "Update", false));
        assert!(heading(&Some(Some(VERSION.to_string()))).2);
        assert!(heading(&Some(Some(String::from("999.0.0")))).2);
    }
}
