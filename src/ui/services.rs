use std::fs::{self, OpenOptions};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Frame, Layout, RichText, Sense, TextEdit, Ui, Vec2};

use super::config::{config_dir, escape, home_dir, unescape};
use super::icons::Icon;
use super::theme::Palette;
use super::{action_button, card, card_title, empty_hint, ghost_button, open_path, primary_button};

const KINDS: [&str; 6] = ["custom", "web", "database", "cache", "queue", "worker"];

#[derive(Clone, Debug)]
pub struct ServiceDef {
    pub name: String,
    pub command: String,
    pub cwd: String,
    pub port: u16,
    pub kind: String,
    pub autostart: bool,
}

impl ServiceDef {
    fn blank() -> Self {
        Self {
            name: String::new(),
            command: String::new(),
            cwd: home_dir().to_string_lossy().into_owned(),
            port: 0,
            kind: "custom".to_string(),
            autostart: false,
        }
    }
}

#[derive(Default)]
struct Runtime {
    child: Option<Child>,
    log: Option<PathBuf>,
}

pub struct ServiceManager {
    defs: Vec<ServiceDef>,
    runtimes: Vec<Runtime>,
    up: Vec<bool>,
    editing: Option<usize>,
    form_open: bool,
    draft: ServiceDef,
    last_tick: Option<Instant>,
    pub last_error: Option<String>,
    path: PathBuf,
}

impl ServiceManager {
    pub fn load() -> (Self, Option<String>) {
        let path = config_dir().join("services.tsv");
        let (defs, warning) = load_defs(&path);
        let n = defs.len();
        (
            Self {
                defs,
                runtimes: (0..n).map(|_| Runtime::default()).collect(),
                up: vec![false; n],
                editing: None,
                form_open: false,
                draft: ServiceDef::blank(),
                last_tick: None,
                last_error: warning.clone(),
                path,
            },
            warning,
        )
    }

    pub fn start_autostart(&mut self) -> (usize, Option<String>) {
        let mut started = 0;
        let mut errors = Vec::new();
        for i in 0..self.defs.len() {
            if !self.defs[i].autostart {
                continue;
            }
            match self.start(i) {
                Ok(()) => started += 1,
                Err(e) => errors.push(format!("{}: {e}", self.defs[i].name)),
            }
        }
        let error = if errors.is_empty() {
            None
        } else {
            Some(errors.join("; "))
        };
        if error.is_some() {
            self.last_error = error.clone();
        }
        (started, error)
    }

    pub fn tick(&mut self, ctx: &egui::Context, active: bool) {
        for i in 0..self.runtimes.len() {
            if let Some(child) = self.runtimes[i].child.as_mut() {
                if let Ok(Some(_)) = child.try_wait() {
                    self.runtimes[i].child = None;
                }
            }
        }
        if active {
            let due = self
                .last_tick
                .map(|t| t.elapsed() >= Duration::from_millis(1500))
                .unwrap_or(true);
            if due {
                self.last_tick = Some(Instant::now());
                for i in 0..self.defs.len() {
                    self.up[i] = self.defs[i].port > 0 && port_open(self.defs[i].port);
                }
            }
        }
        if self.runtimes.iter().any(|r| r.child.is_some()) {
            ctx.request_repaint_after(Duration::from_millis(900));
        }
    }

    pub fn len(&self) -> usize {
        self.defs.len()
    }

    pub fn up_count(&self) -> usize {
        self.defs
            .iter()
            .enumerate()
            .filter(|(i, d)| self.is_running(*i) || (d.port > 0 && self.up[*i]))
            .count()
    }

    pub fn managed_count(&self) -> usize {
        self.runtimes.iter().filter(|r| r.child.is_some()).count()
    }

    fn is_running(&self, i: usize) -> bool {
        self.runtimes
            .get(i)
            .map(|r| r.child.is_some())
            .unwrap_or(false)
    }

    fn start(&mut self, i: usize) -> Result<(), String> {
        let def = self
            .defs
            .get(i)
            .cloned()
            .ok_or_else(|| "service no longer exists".to_string())?;
        if self.runtimes[i].child.is_some() {
            return Err("already running".to_string());
        }
        if def.command.trim().is_empty() {
            return Err("command is empty".to_string());
        }
        if def.port > 0 && port_open(def.port) {
            return Err(format!("port {} is already in use", def.port));
        }
        let cwd = if def.cwd.trim().is_empty() {
            home_dir()
        } else {
            PathBuf::from(&def.cwd)
        };
        if !cwd.is_dir() {
            return Err(format!("working directory not found: {}", cwd.display()));
        }
        let logs = config_dir().join("logs");
        fs::create_dir_all(&logs)
            .map_err(|e| format!("could not create {}: {e}", logs.display()))?;
        let log = logs.join(format!("{}.log", safe_name(&def.name, i)));
        let out = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log)
            .map_err(|e| format!("could not open {}: {e}", log.display()))?;
        let err = out
            .try_clone()
            .map_err(|e| format!("could not open {}: {e}", log.display()))?;

        #[cfg(unix)]
        let mut cmd = {
            let mut c = Command::new("sh");
            c.arg("-c").arg(&def.command);
            use std::os::unix::process::CommandExt;
            c.process_group(0);
            c
        };
        #[cfg(not(unix))]
        let mut cmd = {
            let mut c = Command::new("cmd");
            c.arg("/C").arg(&def.command);
            c
        };
        cmd.current_dir(&cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::from(out))
            .stderr(Stdio::from(err));
        let child = cmd
            .spawn()
            .map_err(|e| format!("could not start `{}`: {e}", def.command))?;
        self.runtimes[i] = Runtime {
            child: Some(child),
            log: Some(log),
        };
        self.last_error = None;
        Ok(())
    }

    fn stop(&mut self, i: usize) {
        if let Some(mut rt) = self.runtimes.get_mut(i) {
            kill_runtime(&mut rt);
        }
        if let Some(slot) = self.up.get_mut(i) {
            *slot = self.defs[i].port > 0 && port_open(self.defs[i].port);
        }
    }

    fn save(&mut self) {
        match save_defs(&self.path, &self.defs) {
            Ok(()) => {
                if self.form_open {
                    self.last_error = None;
                }
            }
            Err(e) => self.last_error = Some(e),
        }
    }

    fn open_form(&mut self, index: Option<usize>) {
        self.form_open = true;
        self.editing = index;
        self.draft = index
            .and_then(|i| self.defs.get(i).cloned())
            .unwrap_or_else(ServiceDef::blank);
    }

    fn close_form(&mut self) {
        self.form_open = false;
        self.editing = None;
    }

    fn commit(&mut self) {
        let name = self.draft.name.trim().to_string();
        let command = self.draft.command.trim().to_string();
        if name.is_empty() {
            self.last_error = Some("name is required".to_string());
            return;
        }
        if command.is_empty() {
            self.last_error = Some("command is required".to_string());
            return;
        }
        let mut def = self.draft.clone();
        def.name = name;
        def.command = command;
        if def.kind.trim().is_empty() {
            def.kind = "custom".to_string();
        }
        if let Some(i) = self.editing {
            if let Some(slot) = self.defs.get_mut(i) {
                *slot = def;
            }
        } else {
            self.defs.push(def);
            self.runtimes.push(Runtime::default());
            self.up.push(false);
        }
        self.save();
        self.close_form();
        self.last_tick = None;
    }

    fn delete(&mut self, i: usize) {
        if i >= self.defs.len() {
            return;
        }
        self.stop(i);
        self.defs.remove(i);
        self.runtimes.remove(i);
        self.up.remove(i);
        if self.editing == Some(i) {
            self.close_form();
        } else if let Some(editing) = self.editing {
            if editing > i {
                self.editing = Some(editing - 1);
            }
        }
        self.save();
        self.last_tick = None;
    }

    pub fn show(&mut self, ui: &mut Ui, p: &Palette) {
        self.tick(ui.ctx(), true);

        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new("Services").color(p.text).size(22.0).strong());
                ui.label(
                    RichText::new("Define any local process, run it, and keep the command with the workspace.")
                        .color(p.muted)
                        .size(11.0),
                );
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if primary_button(ui, "Add service", Icon::Plus, p).clicked() {
                    self.open_form(None);
                }
                if ghost_button(ui, "Logs", Icon::FileText, p).clicked() {
                    let logs = config_dir().join("logs");
                    let _ = fs::create_dir_all(&logs);
                    if let Err(e) = open_path(&logs) {
                        self.last_error = Some(e);
                    }
                }
            });
        });
        ui.add_space(12.0);

        if let Some(error) = self.last_error.clone() {
            Frame::new()
                .fill(super::theme::alpha(p.danger, 24))
                .corner_radius(8)
                .inner_margin(10)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(error).color(p.danger).size(11.0));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if action_button(ui, "Dismiss", Icon::Close, false, p, true).clicked() {
                                self.last_error = None;
                            }
                        });
                    });
                });
            ui.add_space(10.0);
        }

        if self.form_open {
            self.form(ui, p);
            ui.add_space(12.0);
        }

        let managed = self.managed_count();
        let up = self.up_count();
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!(
                    "{} defined  ·  {managed} managed  ·  {up} listening",
                    self.defs.len()
                ))
                .color(p.faint)
                .size(10.5),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ghost_button(ui, "Refresh", Icon::Refresh, p).clicked() {
                    self.last_tick = None;
                    self.tick(ui.ctx(), true);
                }
            });
        });
        ui.add_space(8.0);

        if self.defs.is_empty() {
            empty_hint(
                ui,
                Icon::Server,
                "No services defined",
                "Add a command such as `php -S 127.0.0.1:8080` or `python3 -m http.server 8080`. Each one starts in its own process group and logs to ~/.config/glint/logs.",
                p,
            );
            return;
        }

        let mut action: Option<(usize, RowAction)> = None;
        for i in 0..self.defs.len() {
            let def = &self.defs[i];
            let managed = self.is_running(i);
            let listening = self.up[i];
            let busy = managed || listening;
            Frame::new()
                .fill(p.field)
                .stroke(egui::Stroke::new(1.0, p.border))
                .corner_radius(9)
                .inner_margin(12)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let (dot, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                        ui.painter().circle_filled(
                            dot.center(),
                            4.0,
                            if busy { p.success } else { p.faint },
                        );
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&def.name).color(p.text).size(13.0).strong());
                                ui.label(
                                    RichText::new(format!("{} · :{}", def.kind, def.port))
                                        .color(p.faint)
                                        .size(10.0),
                                );
                                if listening && !managed {
                                    ui.label(RichText::new("external").color(p.warning).size(10.0));
                                }
                            });
                            ui.label(
                                RichText::new(if def.command.is_empty() {
                                    "no command"
                                } else {
                                    &def.command
                                })
                                .color(p.muted)
                                .size(10.5)
                                .monospace(),
                            );
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if action_button(ui, "Delete", Icon::Trash, false, p, true).clicked() {
                                action = Some((i, RowAction::Delete));
                            }
                            if action_button(ui, "Edit", Icon::Wrench, false, p, true).clicked() {
                                action = Some((i, RowAction::Edit));
                            }
                            if managed {
                                if action_button(ui, "Stop", Icon::Close, false, p, true).clicked() {
                                    action = Some((i, RowAction::Stop));
                                }
                            } else if action_button(
                                ui,
                                "Start",
                                Icon::Play,
                                false,
                                p,
                                !listening,
                            )
                            .clicked()
                            {
                                action = Some((i, RowAction::Start));
                            }
                        });
                    });
                });
            ui.add_space(8.0);
        }

        if let Some((i, act)) = action {
            match act {
                RowAction::Start => {
                    let name = self.defs[i].name.clone();
                    if let Err(e) = self.start(i) {
                        self.last_error = Some(format!("{name}: {e}"));
                    }
                    self.last_tick = None;
                }
                RowAction::Stop => {
                    self.stop(i);
                    self.last_tick = None;
                }
                RowAction::Edit => self.open_form(Some(i)),
                RowAction::Delete => self.delete(i),
            }
        }
    }

    fn form(&mut self, ui: &mut Ui, p: &Palette) {
        card(ui, p, |ui| {
            card_title(
                ui,
                if self.editing.is_some() {
                    "Edit service"
                } else {
                    "New service"
                },
                "Shell command, working directory, optional TCP port for health.",
                p,
            );
            ui.add_space(10.0);

            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("Name").color(p.muted).size(10.5));
                    ui.add_sized(
                        [260.0, 28.0],
                        TextEdit::singleline(&mut self.draft.name).hint_text("My API"),
                    );
                });
                ui.vertical(|ui| {
                    ui.label(RichText::new("Kind").color(p.muted).size(10.5));
                    egui::ComboBox::from_id_salt("service-kind")
                        .selected_text(&self.draft.kind)
                        .width(120.0)
                        .show_ui(ui, |ui| {
                            for kind in KINDS {
                                ui.selectable_value(
                                    &mut self.draft.kind,
                                    kind.to_string(),
                                    kind,
                                );
                            }
                        });
                });
                ui.vertical(|ui| {
                    ui.label(RichText::new("Port").color(p.muted).size(10.5));
                    ui.add(
                        egui::DragValue::new(&mut self.draft.port)
                            .range(0..=65535)
                            .speed(1),
                    );
                });
                ui.vertical(|ui| {
                    ui.add_space(15.0);
                    ui.checkbox(&mut self.draft.autostart, "Start with glint");
                });
            });

            ui.add_space(8.0);
            ui.label(RichText::new("Command").color(p.muted).size(10.5));
            ui.add(
                TextEdit::singleline(&mut self.draft.command)
                    .hint_text("php -S 127.0.0.1:8080")
                    .desired_width(f32::INFINITY),
            );
            ui.label(
                RichText::new("Runs via sh -c in its own process group; port 0 disables the check.")
                    .color(p.faint)
                    .size(9.5),
            );

            ui.add_space(8.0);
            ui.label(RichText::new("Working directory").color(p.muted).size(10.5));
            ui.horizontal(|ui| {
                ui.add(
                    TextEdit::singleline(&mut self.draft.cwd)
                        .hint_text("/home/you/project")
                        .desired_width(ui.available_width() - 38.0),
                );
                if action_button(ui, "", Icon::Folder, false, p, true)
                    .on_hover_text("Use home directory")
                    .clicked()
                {
                    self.draft.cwd = home_dir().to_string_lossy().into_owned();
                }
            });

            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if primary_button(
                    ui,
                    if self.editing.is_some() {
                        "Save changes"
                    } else {
                        "Create service"
                    },
                    Icon::Check,
                    p,
                )
                .clicked()
                {
                    self.commit();
                }
                if ghost_button(ui, "Cancel", Icon::Close, p).clicked() {
                    self.close_form();
                }
            });
        });
    }
}

impl Drop for ServiceManager {
    fn drop(&mut self) {
        for rt in &mut self.runtimes {
            kill_runtime(rt);
        }
    }
}

enum RowAction {
    Start,
    Stop,
    Edit,
    Delete,
}

fn kill_runtime(rt: &mut Runtime) {
    if let Some(mut child) = rt.child.take() {
        #[cfg(unix)]
        {
            let pid = child.id();
            let _ = Command::new("kill")
                .arg("-TERM")
                .arg("--")
                .arg(format!("-{pid}"))
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        // child is `cmd /C`; killing only it would leave the real server running.
        #[cfg(windows)]
        {
            let _ = Command::new("taskkill")
                .args(["/T", "/F", "/PID"])
                .arg(child.id().to_string())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        let _ = child.kill();
        let _ = child.wait();
    }
    rt.log = None;
}

fn safe_name(name: &str, index: usize) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars().take(40) {
        if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
            out.push(c);
        } else if c.is_whitespace() || c == '/' || c == '\\' || c == '.' {
            out.push('_');
        }
    }
    if out.trim_matches('_').is_empty() {
        out = format!("service-{index}");
    }
    out
}

pub(crate) fn port_open(port: u16) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    TcpStream::connect_timeout(&addr, Duration::from_millis(25)).is_ok()
}

fn load_defs(path: &Path) -> (Vec<ServiceDef>, Option<String>) {
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Vec::new(), None),
        Err(e) => {
            return (
                Vec::new(),
                Some(format!("could not read {}: {e}", path.display())),
            )
        }
    };
    let mut defs = Vec::new();
    let mut error = None;
    for (n, line) in text.lines().enumerate() {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split('\t');
        let name = parts.next().unwrap_or("");
        let command = parts.next().unwrap_or("");
        let cwd = parts.next().unwrap_or("");
        let port = parts.next().unwrap_or("0");
        let kind = parts.next().unwrap_or("custom");
        let autostart = parts.next().unwrap_or("0");
        let port = match port.parse::<u16>() {
            Ok(v) => v,
            Err(_) => {
                error = Some(format!("{}:{} invalid port", path.display(), n + 1));
                continue;
            }
        };
        let name = unescape(name).trim().to_string();
        if name.is_empty() {
            error = Some(format!("{}:{} missing name", path.display(), n + 1));
            continue;
        }
        defs.push(ServiceDef {
            name,
            command: unescape(command),
            cwd: unescape(cwd),
            port,
            kind: unescape(kind),
            autostart: autostart == "1",
        });
    }
    (defs, error)
}

fn save_defs(path: &Path, defs: &[ServiceDef]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("could not create {}: {e}", parent.display()))?;
    }
    let mut out = String::from("# glint services v1\n");
    for d in defs {
        out.push_str(&escape(&d.name));
        out.push('\t');
        out.push_str(&escape(&d.command));
        out.push('\t');
        out.push_str(&escape(&d.cwd));
        out.push('\t');
        out.push_str(&d.port.to_string());
        out.push('\t');
        out.push_str(&escape(&d.kind));
        out.push('\t');
        out.push_str(if d.autostart { "1" } else { "0" });
        out.push('\n');
    }
    let tmp = path.with_extension("tsv.tmp");
    fs::write(&tmp, out).map_err(|e| format!("could not write {}: {e}", tmp.display()))?;
    fs::rename(&tmp, path)
        .map_err(|e| format!("could not replace {}: {e}", path.display()))
}
