//! Self-update: check the latest GitHub release, download, verify, and swap the running exe.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::OnceLock;
use std::time::Duration;

use eframe::egui::{self, RichText, Ui};
use serde_json::Value;

use super::config::config_dir;
use super::icons::Icon;
use super::theme::{bold, Glass, Palette};
use super::{action_button, badge, card, card_title, ghost_button, segment, setting_label};

const RELEASES_URL: &str = "https://api.github.com/repos/madmouse17/glint/releases/latest";
const RELEASES_PAGE: &str = "https://github.com/madmouse17/glint/releases";
const BIN: &str = if cfg!(windows) { "glint.exe" } else { "glint" };
const PRERELEASE: &str = "The latest release is a pre-release or draft.";

/// Path of the exe as launched; on Linux `current_exe()` follows the rename done by the swap.
static EXE: OnceLock<PathBuf> = OnceLock::new();

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum UpdateMode {
    #[default]
    Manual,
    Auto,
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct UpdateSettings {
    pub mode: UpdateMode,
    pub auto_download: bool,
    pub skipped: String,
}

impl UpdateSettings {
    pub fn to_pairs(&self) -> Vec<(&'static str, String)> {
        let mode = if self.mode == UpdateMode::Auto { "auto" } else { "manual" };
        vec![
            ("update_mode", mode.to_string()),
            ("update_auto_download", u8::from(self.auto_download).to_string()),
            ("update_skipped", self.skipped.clone()),
        ]
    }

    /// Returns true when `key` belongs to the updater.
    pub fn apply(&mut self, key: &str, value: &str) -> bool {
        match key {
            "update_mode" => self.mode = if value == "auto" { UpdateMode::Auto } else { UpdateMode::Manual },
            "update_auto_download" => self.auto_download = value == "1",
            "update_skipped" => self.skipped = value.to_string(),
            _ => return false,
        }
        true
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Release {
    pub version: String,
    pub asset: String,
    pub zip_url: String,
    /// None when the release has no `.sha256` asset; such a release is never installed.
    pub sha_url: Option<String>,
    pub size: u64,
    pub notes: String,
    pub html_url: String,
    pub published_at: String,
}

pub enum UpdateAction {
    OpenUrl(String),
    /// Stop the stack gracefully, then call `Updater::apply`.
    StopStackThenApply,
    /// Call `relaunch()` and close the window.
    Restart,
}

pub fn parse_version(s: &str) -> Option<(u64, u64, u64)> {
    let core = s.trim().trim_start_matches('v').split(['-', '+']).next()?;
    let mut parts = core.split('.').map(|part| part.parse::<u64>().ok());
    let version = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(version)
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    matches!((parse_version(candidate), parse_version(current)), (Some(a), Some(b)) if a > b)
}

pub fn asset_name(version: &str, os: &str, arch: &str) -> String {
    format!("glint-{version}-{os}-{arch}.zip")
}

pub fn parse_sha256_file(text: &str) -> Option<String> {
    text.split_whitespace()
        .find(|token| token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_ascii_lowercase)
}

pub fn pick_assets(json: &Value, os: &str, arch: &str) -> Result<Release, String> {
    if json["draft"] == true || json["prerelease"] == true {
        return Err(PRERELEASE.to_string());
    }
    let tag = json["tag_name"].as_str().unwrap_or_default();
    let version = tag.trim_start_matches('v');
    // The version becomes a file name, so it must not carry path characters.
    if parse_version(version).is_none() || !version.chars().all(|c| c.is_ascii_alphanumeric() || ".-+_".contains(c)) {
        return Err(format!("The release has a version tag glint cannot read: {tag:?}"));
    }
    let asset = asset_name(version, os, arch);
    let (mut zip, mut sha_url) = (None, None);
    for item in json["assets"].as_array().into_iter().flatten() {
        let url = item["browser_download_url"]
            .as_str()
            .filter(|u| u.starts_with("https://") || u.starts_with("http://127.0.0.1"))
            .map(String::from);
        match item["name"].as_str() {
            Some(name) if name == asset => zip = url.map(|u| (u, item["size"].as_u64().unwrap_or(0))),
            Some(name) if name.strip_suffix(".sha256") == Some(&asset) => sha_url = url,
            _ => {}
        }
    }
    let (zip_url, size) = zip.ok_or_else(|| format!("glint {version} has no download for this system ({os} {arch})."))?;
    let text = |key: &str| json[key].as_str().unwrap_or_default().to_string();
    Ok(Release {
        version: version.to_string(),
        asset,
        zip_url,
        sha_url,
        size,
        notes: text("body"),
        html_url: Some(text("html_url")).filter(|u| u.starts_with("https://")).unwrap_or_else(|| RELEASES_PAGE.to_string()),
        published_at: text("published_at"),
    })
}

fn platform() -> (&'static str, &'static str) {
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    };
    (std::env::consts::OS, arch)
}

/// A command with no console window on Windows and no inherited stdin/stderr.
fn hidden(program: &str) -> Command {
    let mut cmd = Command::new(program);
    cmd.stdin(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}

/// Windows ships bsdtar, which reads zip; a GNU tar earlier on PATH (Git) does not.
fn tar() -> String {
    match std::env::var("SystemRoot") {
        Ok(root) if cfg!(windows) => format!("{root}\\System32\\tar.exe"),
        _ => String::from("tar"),
    }
}

fn mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1_048_576.0)
}

pub(super) fn old_path(target: &Path) -> PathBuf {
    let stem = target.file_stem().unwrap_or_default().to_string_lossy();
    let ext = target.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    target.with_file_name(format!("{stem}.old{ext}"))
}

fn exe_dir(target: &Path) -> PathBuf {
    target.parent().map(PathBuf::from).unwrap_or_default()
}

fn writable(dir: &Path) -> bool {
    let probe = dir.join(".glint-update-probe");
    let ok = fs::write(&probe, b"").is_ok();
    let _ = fs::remove_file(&probe);
    ok
}

fn not_writable(dir: &Path) -> String {
    format!(
        "glint cannot write to its own folder ({}). Download the new version from the release page instead.",
        dir.display()
    )
}

/// Ok(None) means up to date.
fn check(url: &str, current: &str) -> Result<Option<Release>, String> {
    let out = hidden("curl")
        .args(["-sSL", "--max-time", "10", "-H", "User-Agent: glint", "-H", "Accept: application/vnd.github+json"])
        .args(["-w", "\n%{http_code}", url])
        .output()
        .map_err(|e| format!("Could not run curl: {e}"))?;
    match out.status.code() {
        Some(0) => {}
        Some(5..=7) => return Err(String::from("You appear to be offline: the update server could not be reached.")),
        Some(28) => return Err(String::from("The update server did not answer within 10 seconds.")),
        code => return Err(format!("Could not contact the update server (curl exit {code:?}).")),
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let (body, code) = text.rsplit_once('\n').unwrap_or(("", &text));
    match code.trim() {
        "200" => {}
        "403" | "429" => return Err(String::from("GitHub's hourly request limit was reached. Try again in an hour.")),
        "404" => return Err(String::from("No glint release has been published yet.")),
        other => return Err(format!("The update server answered with HTTP {other}.")),
    }
    let json: Value = serde_json::from_str(body)
        .map_err(|_| String::from("The update server sent an answer glint could not read."))?;
    if !is_newer(json["tag_name"].as_str().unwrap_or_default(), current) {
        return Ok(None);
    }
    let (os, arch) = platform();
    match pick_assets(&json, os, arch) {
        Err(e) if e == PRERELEASE => Ok(None),
        other => other.map(Some),
    }
}

fn download(url: &str, part: &Path, size: u64, tx: &Sender<Msg>) -> Result<(), String> {
    let len = || fs::metadata(part).map(|m| m.len()).unwrap_or(0);
    // First try resumes a leftover .part; if that fails, start over once.
    for resume in [true, false] {
        let mut cmd = hidden("curl");
        cmd.args(["-fsSL", "--retry", "2", "--connect-timeout", "15"]);
        if resume {
            cmd.args(["-C", "-"]);
        } else {
            let _ = fs::remove_file(part);
        }
        let mut child = cmd
            .arg("-o")
            .arg(part)
            .arg(url)
            .stdout(Stdio::null())
            .spawn()
            .map_err(|e| format!("Could not run curl: {e}"))?;
        let status = loop {
            if let Some(status) = child.try_wait().map_err(|e| format!("Could not wait for curl: {e}"))? {
                break status;
            }
            let fraction = if size > 0 { len() as f32 / size as f32 } else { 0.0 };
            let _ = tx.send(Msg::Step(format!("Downloading {} of {}", mb(len()), mb(size)), fraction));
            std::thread::sleep(Duration::from_millis(200));
        };
        if status.success() {
            return Ok(());
        }
        if len() == 0 {
            break;
        }
    }
    Err(String::from("The download failed. Check your connection and try again."))
}

fn file_sha256(file: &Path) -> Result<String, String> {
    let path = file.to_string_lossy();
    let (program, args): (&str, Vec<&str>) = if cfg!(windows) {
        ("certutil", vec!["-hashfile", &path, "SHA256"])
    } else if cfg!(target_os = "macos") {
        ("shasum", vec!["-a", "256", &path])
    } else {
        ("sha256sum", vec![&path])
    };
    let out = hidden(program).args(args).output().map_err(|e| format!("Could not run {program}: {e}"))?;
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find_map(parse_sha256_file)
        .ok_or_else(|| format!("Could not compute the SHA256 of {}", file.display()))
}

/// Download (if needed), verify, and extract. Leaves the new binary at `work/staged/<BIN>`.
fn stage(rel: &Release, work: &Path, tx: &Sender<Msg>) -> Result<(), String> {
    fs::create_dir_all(work).map_err(|e| format!("Could not create {}: {e}", work.display()))?;
    let sha_url = rel
        .sha_url
        .as_ref()
        .ok_or_else(|| format!("glint {} was published without a SHA256 checksum, so it will not be installed.", rel.version))?;
    let zip = work.join(&rel.asset);
    if !zip.is_file() {
        let part = work.join(format!("{}.part", rel.asset));
        download(&rel.zip_url, &part, rel.size, tx)?;
        fs::rename(&part, &zip).map_err(|e| format!("Could not save the download: {e}"))?;
    }

    let _ = tx.send(Msg::Step(String::from("Verifying the download"), 1.0));
    let out = hidden("curl")
        .args(["-fsSL", "--max-time", "30", sha_url])
        .output()
        .map_err(|e| format!("Could not run curl: {e}"))?;
    let expected = parse_sha256_file(&String::from_utf8_lossy(&out.stdout))
        .filter(|_| out.status.success())
        .ok_or_else(|| String::from("Could not fetch the SHA256 checksum, so nothing was installed."))?;
    if file_sha256(&zip)? != expected {
        let _ = fs::remove_file(&zip);
        return Err(format!(
            "SHA256 mismatch for {}: the download is damaged or was altered. Nothing was installed.",
            rel.asset
        ));
    }

    let _ = tx.send(Msg::Step(String::from("Extracting"), 1.0));
    let staged = work.join("staged");
    let _ = fs::remove_dir_all(&staged);
    fs::create_dir_all(&staged).map_err(|e| format!("Could not create {}: {e}", staged.display()))?;
    let ok = |cmd: &mut Command| cmd.stdout(Stdio::null()).status().is_ok_and(|s| s.success());
    // GNU tar (most Linux) cannot read zip: fall back to unzip, then Python's zipfile.
    let extracted = ok(hidden(&tar()).arg("-xf").arg(&zip).arg("-C").arg(&staged))
        || (cfg!(unix) && ok(hidden("unzip").arg("-oq").arg(&zip).arg("-d").arg(&staged)))
        || (cfg!(unix) && ok(hidden("python3").args(["-m", "zipfile", "-e"]).arg(&zip).arg(&staged)));
    if !extracted {
        return Err(format!("Could not extract {}.", rel.asset));
    }
    if fs::metadata(staged.join(BIN)).map(|m| m.len()).unwrap_or(0) == 0 {
        return Err(format!("{} does not contain {BIN}.", rel.asset));
    }
    Ok(())
}

/// Move the current exe aside and copy the new one in; any failure puts the old exe back.
pub(super) fn swap(target: &Path, new: &Path) -> Result<(), String> {
    let old = old_path(target);
    let _ = fs::remove_file(&old);
    fs::rename(target, &old)
        .map_err(|e| format!("Could not move the current glint aside ({e}). It was left untouched."))?;
    let copied = fs::copy(new, target).map_err(|e| e.to_string()).and_then(|_| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(target, fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
        }
        Ok(())
    });
    if let Err(e) = copied {
        let _ = fs::remove_file(target);
        let _ = fs::rename(&old, target);
        return Err(format!("Could not install the new version ({e}). The current version was restored."));
    }
    Ok(())
}

fn cleanup(target: &Path, work: &Path) {
    let _ = fs::remove_file(old_path(target));
    let _ = fs::remove_dir_all(work.join("staged"));
}

/// Call at startup: removes the previous exe left by an update and the staging directory.
pub fn cleanup_old() {
    if let Ok(exe) = std::env::current_exe() {
        cleanup(&exe, &config_dir().join("update"));
    }
}

/// Starts the (new) exe with the same arguments; the caller then closes the window.
pub fn relaunch() -> Result<(), String> {
    let exe = EXE
        .get()
        .cloned()
        .or_else(|| std::env::current_exe().ok())
        .ok_or_else(|| String::from("Could not find the glint executable."))?;
    Command::new(&exe)
        // Not `--tray`: a login launch that updates comes back with its window shown.
        .args(std::env::args_os().skip(1).filter(|a| a != "--tray"))
        .spawn()
        .map(drop)
        .map_err(|e| format!("Could not start {}: {e}", exe.display()))
}

#[derive(Debug)]
enum State {
    Idle,
    Checking,
    UpToDate,
    Available,
    Working(String, f32),
    Done,
    Error(String),
}

enum Msg {
    /// Check result, and whether the exe directory is writable.
    Checked(Result<Option<Release>, String>, bool),
    Step(String, f32),
    /// Job result, and whether the job included the swap.
    Finished(Result<(), String>, bool),
}

pub struct Updater {
    current: String,
    settings: UpdateSettings,
    changed: bool,
    state: State,
    release: Option<Release>,
    writable: bool,
    staged: bool,
    /// The running job was started in the background, so its failures are not shown.
    silent: bool,
    toast: Option<String>,
    rx: Option<Receiver<Msg>>,
    target: PathBuf,
    work: PathBuf,
}

impl Updater {
    pub fn new(current: &str, settings: UpdateSettings) -> Self {
        let target = std::env::current_exe().unwrap_or_default();
        EXE.get_or_init(|| target.clone());
        Self {
            current: current.to_string(),
            settings,
            changed: false,
            state: State::Idle,
            release: None,
            writable: true,
            staged: false,
            silent: false,
            toast: None,
            rx: None,
            target,
            work: config_dir().join("update"),
        }
    }

    pub fn on_launch(&mut self) {
        if self.settings.mode == UpdateMode::Auto {
            self.start_check(true);
        }
    }

    pub fn tick(&mut self, ctx: &egui::Context) {
        self.poll();
        if self.rx.is_some() {
            ctx.request_repaint_after(Duration::from_millis(150));
        }
    }

    /// A newer version the user has not skipped.
    pub fn available(&self) -> Option<&str> {
        let version = self.release.as_ref()?.version.as_str();
        (version != self.settings.skipped && !matches!(self.state, State::Done)).then_some(version)
    }

    /// The update is in place and waits for a restart.
    pub fn installed(&self) -> bool {
        matches!(self.state, State::Done)
    }

    /// A check or a download is running.
    pub fn busy(&self) -> bool {
        self.rx.is_some()
    }

    /// Check now, on a click: the result is also said in a toast.
    pub fn check(&mut self) {
        self.start_check(false);
    }

    pub fn take_toast(&mut self) -> Option<String> {
        self.toast.take()
    }

    pub fn settings(&self) -> &UpdateSettings {
        &self.settings
    }

    pub fn settings_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// Download (unless already staged), verify, and swap. Call after the stack has stopped.
    pub fn apply(&mut self) {
        self.silent = false;
        self.start_job(true);
    }

    fn spawn(&mut self, job: impl FnOnce(Sender<Msg>) + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        std::thread::spawn(move || job(tx));
    }

    fn start_check(&mut self, silent: bool) {
        if self.rx.is_some() {
            return;
        }
        self.silent = silent;
        self.state = State::Checking;
        let url = std::env::var("GLINT_UPDATE_URL").unwrap_or_else(|_| RELEASES_URL.to_string());
        let (current, dir) = (self.current.clone(), exe_dir(&self.target));
        self.spawn(move |tx| {
            let _ = tx.send(Msg::Checked(check(&url, &current), writable(&dir)));
        });
    }

    fn start_job(&mut self, install: bool) {
        let Some(rel) = self.release.clone().filter(|_| self.rx.is_none()) else { return };
        let (target, work, staged) = (self.target.clone(), self.work.clone(), self.staged);
        self.state = State::Working(String::from("Starting"), 0.0);
        self.spawn(move |tx| {
            let run = || {
                let dir = exe_dir(&target);
                if install && !writable(&dir) {
                    return Err(not_writable(&dir));
                }
                let bin = work.join("staged").join(BIN);
                if !staged || !bin.is_file() {
                    stage(&rel, &work, &tx)?;
                }
                if install {
                    let _ = tx.send(Msg::Step(String::from("Installing"), 1.0));
                    swap(&target, &bin)?;
                    let _ = fs::remove_file(work.join(&rel.asset));
                }
                Ok(())
            };
            let _ = tx.send(Msg::Finished(run(), install));
        });
    }

    fn poll(&mut self) {
        let Some(rx) = &self.rx else { return };
        for msg in rx.try_iter().collect::<Vec<_>>() {
            match msg {
                Msg::Step(text, fraction) => self.state = State::Working(text, fraction),
                Msg::Checked(result, writable) => {
                    self.rx = None;
                    self.writable = writable;
                    match result {
                        Ok(Some(rel)) => {
                            let wanted = self.silent && rel.version != self.settings.skipped;
                            // A check the user clicked always answers, wherever the click was.
                            if wanted || !self.silent {
                                self.toast = Some(format!("glint {} is available", rel.version));
                            }
                            self.staged = false;
                            self.release = Some(rel);
                            self.state = State::Available;
                            if wanted && writable && self.settings.auto_download && self.settings.mode == UpdateMode::Auto {
                                self.start_job(false);
                            }
                        }
                        Ok(None) => {
                            self.release = None;
                            self.state = State::UpToDate;
                            if !self.silent {
                                self.toast = Some(format!("glint {} is up to date", self.current));
                            }
                        }
                        Err(_) if self.silent => self.state = State::Idle,
                        Err(e) => {
                            self.toast = Some(e.clone());
                            self.state = State::Error(e);
                        }
                    }
                }
                Msg::Finished(result, installed) => {
                    self.rx = None;
                    self.state = match result {
                        Ok(()) if installed => State::Done,
                        Err(e) if installed || !self.silent => State::Error(e),
                        result => {
                            self.staged = result.is_ok();
                            State::Available
                        }
                    };
                }
            }
        }
    }

    pub fn show(&mut self, ui: &mut Ui, p: &Palette) -> Option<UpdateAction> {
        let mut action = None;
        let busy = self.rx.is_some();
        card(ui, p, |ui| {
            ui.set_width(ui.available_width());
            card_title(ui, "Updates", &format!("Installed version: glint {}", self.current), p);
            ui.add_space(10.0);
            let mut settings = self.settings.clone();
            egui::Grid::new("update-grid").num_columns(2).min_col_width(200.0).spacing([22.0, 14.0]).show(ui, |ui| {
                setting_label(ui, "Check for updates", "Automatic checks in the background each time glint opens", p);
                ui.horizontal(|ui| {
                    for (mode, label, icon) in [(UpdateMode::Manual, "Manual", Icon::Settings), (UpdateMode::Auto, "Automatic", Icon::Refresh)] {
                        if segment(ui, label, icon, settings.mode == mode, p).clicked() {
                            settings.mode = mode;
                        }
                    }
                });
                ui.end_row();
                setting_label(ui, "Download", "Fetch a new version in the background; installing still asks", p);
                ui.add_enabled(
                    settings.mode == UpdateMode::Auto,
                    egui::Checkbox::new(&mut settings.auto_download, "Download automatically"),
                );
                ui.end_row();
            });
            if settings != self.settings {
                self.settings = settings;
                self.changed = true;
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if action_button(ui, "Check for updates", Icon::Refresh, false, p, !busy).clicked() {
                    self.start_check(false);
                }
                ui.add_space(6.0);
                match &self.state {
                    State::Idle | State::Available | State::Error(_) => {}
                    State::Checking => {
                        ui.spinner();
                        badge(ui, "Checking", p.idle_fill, p);
                    }
                    State::UpToDate => {
                        badge(ui, "Up to date", p.success_fill, p);
                    }
                    State::Working(text, fraction) => {
                        ui.add(egui::ProgressBar::new(*fraction).desired_width(320.0).text(text.as_str()));
                    }
                    State::Done => {
                        badge(ui, "Installed", p.success_fill, p);
                    }
                }
            });
            match &self.state {
                State::Done => {
                    ui.add_space(8.0);
                    p.banner(p.success_fill).show_glass(ui, p, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Update installed. Restart glint to start using it.").color(p.text).font(bold(12.0)));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if action_button(ui, "Restart glint", Icon::Check, true, p, true).clicked() {
                                    action = Some(UpdateAction::Restart);
                                }
                            });
                        });
                    });
                }
                State::Error(e) => {
                    ui.add_space(8.0);
                    p.banner(p.danger_fill).show_glass(ui, p, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new(format!("Error: {e}")).color(p.text).size(11.5));
                    });
                }
                _ => {}
            }
            let shown = !matches!(self.state, State::Done | State::Checking);
            let Some(rel) = self.release.clone().filter(|_| shown) else { return };
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("glint {}", rel.version)).color(p.text).font(bold(14.0)));
                badge(ui, "Available", p.accent, p);
                if self.staged {
                    badge(ui, "Downloaded", p.success_fill, p);
                }
            });
            let date = rel.published_at.get(..10).unwrap_or(&rel.published_at);
            ui.label(RichText::new(format!("Published {date} · {}", mb(rel.size))).color(p.muted).size(11.0));
            if !rel.notes.trim().is_empty() {
                ui.add_space(4.0);
                egui::ScrollArea::vertical().id_salt("glint-update-notes").max_height(140.0).show(ui, |ui| {
                    ui.label(RichText::new(rel.notes.trim()).color(p.text).size(11.5));
                });
            }
            if !self.writable {
                ui.add_space(6.0);
                p.banner(p.warning_fill).show_glass(ui, p, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(not_writable(&exe_dir(&self.target))).color(p.text).size(11.5));
                });
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if self.writable && action_button(ui, "Update now", Icon::Download, true, p, !busy).clicked() {
                    action = Some(UpdateAction::StopStackThenApply);
                }
                if action_button(ui, "Skip this version", Icon::Close, false, p, !busy).clicked() {
                    self.settings.skipped = rel.version.clone();
                    self.changed = true;
                    self.release = None;
                    self.state = State::Idle;
                }
                if ghost_button(ui, "Release page", Icon::External, p).clicked() {
                    action = Some(UpdateAction::OpenUrl(rel.html_url.clone()));
                }
            });
        });
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn versions() {
        assert_eq!(parse_version("v0.2.0"), Some((0, 2, 0)));
        assert_eq!(parse_version("0.2.0"), Some((0, 2, 0)));
        assert_eq!(parse_version("1.4.12-beta.1"), Some((1, 4, 12)));
        assert_eq!(parse_version("1.2"), None);
        assert_eq!(parse_version("1.2.3.4"), None);
        assert_eq!(parse_version("latest"), None);
        assert!(is_newer("0.10.0", "0.9.3"));
        assert!(is_newer("v1.0.0", "0.99.99"));
        assert!(!is_newer("0.2.0", "0.2.0"));
        assert!(!is_newer("0.1.9", "0.2.0"));
        assert!(!is_newer("nightly", "0.2.0"));
        assert!(!is_newer("0.3.0", "unknown"));
    }

    #[test]
    fn sha256_file() {
        let hex = "AB".repeat(32);
        assert_eq!(parse_sha256_file(&format!("{hex}  glint.zip\n")), Some(hex.to_lowercase()));
        assert_eq!(parse_sha256_file(&format!("SHA256 hash of x:\r\n{hex}\r\nCertUtil: ok")), Some(hex.to_lowercase()));
        assert_eq!(parse_sha256_file("abc123"), None);
        assert_eq!(parse_sha256_file(&"g".repeat(64)), None);
    }

    fn release_json(base: &str) -> Value {
        let asset = |name: &str, size: u64| json!({"name": name, "size": size, "browser_download_url": format!("{base}/{name}")});
        json!({
            "tag_name": "v0.2.0", "draft": false, "prerelease": false, "body": "Notes",
            "html_url": "https://github.com/madmouse17/glint/releases/tag/v0.2.0",
            "published_at": "2026-11-30T10:00:00Z",
            "assets": [
                asset("glint-0.2.0-linux-x64.zip", 5),
                asset("glint-0.2.0-windows-x64.zip", 7),
                asset("glint-0.2.0-windows-x64.zip.sha256", 90),
            ],
        })
    }

    #[test]
    fn assets() {
        assert_eq!(asset_name("0.2.0", "macos", "arm64"), "glint-0.2.0-macos-arm64.zip");
        let mut json = release_json("https://example.com");
        let rel = pick_assets(&json, "windows", "x64").unwrap();
        assert_eq!(rel.version, "0.2.0");
        assert_eq!(rel.zip_url, "https://example.com/glint-0.2.0-windows-x64.zip");
        assert_eq!(rel.sha_url.as_deref(), Some("https://example.com/glint-0.2.0-windows-x64.zip.sha256"));
        assert_eq!((rel.size, rel.notes.as_str(), rel.published_at.as_str()), (7, "Notes", "2026-11-30T10:00:00Z"));
        assert!(rel.html_url.ends_with("/tag/v0.2.0"));
        assert_eq!(pick_assets(&json, "linux", "x64").unwrap().sha_url, None);
        assert!(pick_assets(&json, "macos", "arm64").unwrap_err().contains("no download for this system"));
        // Plain http is only accepted from the local test server.
        assert!(pick_assets(&release_json("http://example.com"), "windows", "x64").is_err());
        json["prerelease"] = json!(true);
        assert_eq!(pick_assets(&json, "windows", "x64").unwrap_err(), PRERELEASE);
        json["prerelease"] = json!(false);
        json["tag_name"] = json!("v0.2.0-../../x");
        assert!(pick_assets(&json, "windows", "x64").unwrap_err().contains("version tag"));
    }

    #[test]
    fn settings_round_trip() {
        assert_eq!(UpdateSettings::default().mode, UpdateMode::Manual);
        let settings = UpdateSettings { mode: UpdateMode::Auto, auto_download: true, skipped: String::from("0.3.0") };
        let mut loaded = UpdateSettings::default();
        for (key, value) in settings.to_pairs() {
            assert!(loaded.apply(key, &value));
        }
        assert_eq!(loaded, settings);
        assert!(!loaded.apply("theme", "dark"));
    }

    #[test]
    fn swap_rolls_back() {
        let dir = std::env::temp_dir().join(format!("glint-swap-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join(BIN);
        fs::write(&target, b"old").unwrap();
        assert!(swap(&target, &dir.join("missing")).unwrap_err().contains("restored"));
        assert_eq!(fs::read(&target).unwrap(), b"old");
        assert!(!old_path(&target).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    struct Server(std::process::Child);
    #[cfg(windows)]
    impl Drop for Server {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[cfg(windows)]
    fn wait(updater: &mut Updater) {
        for _ in 0..1200 {
            updater.poll();
            if updater.rx.is_none() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("updater job did not finish");
    }

    /// End to end against a local fake release: `cargo test real_update -- --ignored`.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn real_update_against_local_server() {
        let root = std::env::temp_dir().join(format!("glint-update-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let www = root.join("www");
        fs::create_dir_all(&www).unwrap();
        let system = PathBuf::from(std::env::var("SystemRoot").unwrap()).join("System32");
        let (new_exe, old_exe) = (system.join("where.exe"), system.join("ping.exe"));

        fs::copy(&new_exe, www.join(BIN)).unwrap();
        let (os, arch) = platform();
        let asset = asset_name("9.9.9", os, arch);
        assert!(hidden(&tar()).current_dir(&www).args(["-a", "-cf", &asset, BIN]).status().unwrap().success());
        let sha_file = www.join(format!("{asset}.sha256"));
        let good_sha = format!("{}  {asset}\n", file_sha256(&www.join(&asset)).unwrap());
        fs::write(&sha_file, &good_sha).unwrap();

        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let base = format!("http://127.0.0.1:{port}");
        let mut json = release_json(&base);
        json["tag_name"] = json!("v9.9.9");
        json["assets"] = json!([
            {"name": asset, "size": fs::metadata(www.join(&asset)).unwrap().len(), "browser_download_url": format!("{base}/{asset}")},
            {"name": format!("{asset}.sha256"), "size": 90, "browser_download_url": format!("{base}/{asset}.sha256")},
        ]);
        fs::write(www.join("latest.json"), json.to_string()).unwrap();
        let server = Server(
            Command::new("python")
                .args(["-m", "http.server", &port.to_string(), "--bind", "127.0.0.1", "--directory"])
                .arg(&www)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let up = (0..100).any(|_| {
            std::thread::sleep(Duration::from_millis(100));
            std::net::TcpStream::connect(("127.0.0.1", port)).is_ok()
        });
        assert!(up, "python http.server did not start");
        std::env::set_var("GLINT_UPDATE_URL", format!("{base}/latest.json"));

        let scenario = |name: &str| {
            let dir = root.join(name);
            fs::create_dir_all(&dir).unwrap();
            let target = dir.join(BIN);
            fs::copy(&old_exe, &target).unwrap();
            let mut updater = Updater::new("0.1.0", UpdateSettings::default());
            updater.target = target.clone();
            updater.work = root.join(format!("{name}-work"));
            (updater, target)
        };
        let untouched = |target: &Path| {
            assert_eq!(fs::read(target).unwrap(), fs::read(&old_exe).unwrap(), "original exe must be untouched");
            assert!(!old_path(target).exists());
        };

        // 1. Happy path, with the target exe running during the swap.
        let (mut updater, target) = scenario("ok");
        let mut running = Command::new(&target).args(["-n", "30", "127.0.0.1"]).stdout(Stdio::null()).spawn().unwrap();
        updater.start_check(false);
        wait(&mut updater);
        assert_eq!(updater.available(), Some("9.9.9"), "{:?}", updater.state);
        assert!(updater.writable);
        updater.apply();
        wait(&mut updater);
        assert!(matches!(updater.state, State::Done), "{:?}", updater.state);
        assert!(running.try_wait().unwrap().is_none(), "the old exe should still be running");
        assert_eq!(fs::read(&target).unwrap(), fs::read(&new_exe).unwrap());
        let old = old_path(&target);
        assert_eq!(old.file_name().unwrap(), "glint.old.exe");
        assert_eq!(fs::read(&old).unwrap(), fs::read(&old_exe).unwrap());
        assert!(updater.work.join("staged").join(BIN).is_file());
        let _ = running.kill();
        let _ = running.wait();
        cleanup(&target, &updater.work);
        assert!(!old.exists() && !updater.work.join("staged").exists());

        // 2. Corrupted checksum: nothing is installed.
        fs::write(&sha_file, format!("{}  {asset}\n", "0".repeat(64))).unwrap();
        let (mut updater, target) = scenario("badsha");
        updater.start_check(false);
        wait(&mut updater);
        updater.apply();
        wait(&mut updater);
        assert!(matches!(&updater.state, State::Error(e) if e.contains("SHA256")), "{:?}", updater.state);
        untouched(&target);
        fs::write(&sha_file, &good_sha).unwrap();

        // 3. Exe directory not writable (deny "add file" to Everyone).
        let (mut updater, target) = scenario("readonly");
        let dir = exe_dir(&target);
        let icacls = |args: [&str; 2]| assert!(hidden("icacls").arg(&dir).args(args).stdout(Stdio::null()).status().unwrap().success());
        icacls(["/deny", "*S-1-1-0:(WD,AD)"]);
        updater.start_check(false);
        wait(&mut updater);
        let writable = updater.writable;
        updater.apply();
        wait(&mut updater);
        let state = format!("{:?}", updater.state);
        icacls(["/remove:d", "*S-1-1-0"]);
        assert!(!writable);
        assert!(state.contains("cannot write"), "{state}");
        untouched(&target);

        drop(server);
        let _ = fs::remove_dir_all(&root);
    }
}
