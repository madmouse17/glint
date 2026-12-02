//! Sites > Site processes: commands that live next to a site (`php artisan queue:work`,
//! `npm run dev`, ...). Each runs in the project folder with the site's PHP first on PATH,
//! starts and stops with the stack (or by hand), logs to `logs/sites/<key>.log`, and comes
//! back after a crash: at most 5 restarts a minute, then it is marked failed.
//! Definitions live in `site_procs.tsv` next to `sites.tsv`.

use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use eframe::egui::{self, RichText, Ui};

use super::super::config::{escape, unescape};
use super::super::icons::Icon;
use super::super::theme::Palette;
use super::super::{action_button, badge, card, card_title, ghost_button, open_path};
use super::paths::EnvPaths;
use super::platform::run_hidden;
use super::{framework, osprobe, EnvState};

const HEADER: &str = "# glint site processes v1";

pub const PRESETS: [(&str, &str); 5] = [
    ("Queue worker", "php artisan queue:work"),
    ("Scheduler", "php artisan schedule:work"),
    ("Reverb", "php artisan reverb:start"),
    ("Vite (npm)", "npm run dev"),
    ("Vite (bun)", "bun run dev"),
];

#[derive(Clone, Debug, PartialEq)]
pub struct ProcDef {
    pub host: String,
    pub command: String,
    /// Starts when the stack starts and stops with it.
    pub with_site: bool,
}

impl ProcDef {
    /// Stable across edits of other rows: the host plus a hash of the command.
    pub fn key(&self) -> String {
        let mut hash: u32 = 0x811c_9dc5;
        for b in self.command.bytes() {
            hash = (hash ^ u32::from(b)).wrapping_mul(0x0100_0193);
        }
        format!("{}-{hash:08x}", self.host)
    }
}

pub fn file_path() -> PathBuf {
    super::super::config::config_dir().join("site_procs.tsv")
}

pub fn pid_dir(paths: &EnvPaths) -> PathBuf {
    paths.logs().join("sites")
}

pub fn load(path: &Path) -> (Vec<ProcDef>, Option<String>) {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Vec::new(), None),
        Err(e) => return (Vec::new(), Some(format!("Could not read {}: {e}", path.display()))),
    };
    let mut out = Vec::new();
    let mut error = None;
    for (n, line) in text.lines().enumerate() {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        match cols.as_slice() {
            [host, command, with] if matches!(*with, "0" | "1") => out.push(ProcDef { host: unescape(host), command: unescape(command), with_site: *with == "1" }),
            _ => error = Some(format!("{}:{}: expected host, command, 0/1", path.display(), n + 1)),
        }
    }
    (out, error)
}

pub fn save(path: &Path, defs: &[ProcDef]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Could not create {}: {e}", parent.display()))?;
    }
    let mut out = format!("{HEADER}\n");
    for d in defs {
        out.push_str(&format!("{}\t{}\t{}\n", escape(&d.host), escape(&d.command), u8::from(d.with_site)));
    }
    fs::write(path, out).map_err(|e| format!("Could not write {}: {e}", path.display()))
}

/// The command through the platform shell, so `npm` (a `.cmd` on Windows) and pipes work.
pub(super) fn shell(command: &str) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut cmd = Command::new("cmd");
        // `/S /C "<line>"`: cmd strips exactly the outer quotes and runs the line as typed.
        cmd.args(["/D", "/S", "/C"]).raw_arg(format!("\"{command}\""));
        cmd
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::process::CommandExt;
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg(command);
        // Its own process group: stopping signals `npm` and the `node` it started together.
        cmd.process_group(0);
        cmd
    }
}

fn stamp() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let (y, mo, d, h, mi, s) = super::dbtools::civil(secs);
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02} UTC")
}

fn log_line(path: &Path, line: &str) {
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "--- glint {}: {line} ---", stamp());
    }
}

struct Live {
    child: Child,
    pid: u32,
    started: Instant,
}

pub struct SiteProcs {
    pub defs: Vec<ProcDef>,
    pub error: Option<String>,
    running: HashMap<String, Live>,
    /// Restarts of the last minute, by key.
    restarts: HashMap<String, Vec<Instant>>,
    /// A crashed process comes back at this time.
    pending: HashMap<String, Instant>,
    failed: HashMap<String, String>,
    /// Stopped by hand while the stack runs: not started again until the stack restarts.
    held: HashSet<String>,
    /// Started by hand outside the stack: the stack stopping does not stop it.
    manual: HashSet<String>,
    /// Running from `glint env up` (or a glint that crashed): PID from the pid file, not restarted here.
    external: HashMap<String, u32>,
    /// Backoff step; one second (tests use less).
    unit: Duration,
    add_host: String,
    add_command: String,
    log_open: Option<String>,
}

impl SiteProcs {
    pub fn load() -> Self {
        let (defs, error) = load(&file_path());
        Self {
            defs,
            error,
            running: HashMap::new(),
            restarts: HashMap::new(),
            pending: HashMap::new(),
            failed: HashMap::new(),
            held: HashSet::new(),
            manual: HashSet::new(),
            external: HashMap::new(),
            unit: Duration::from_secs(1),
            add_host: String::new(),
            add_command: String::new(),
            log_open: None,
        }
    }

    #[cfg(test)]
    pub fn is_running(&self, key: &str) -> bool {
        self.running.contains_key(key)
    }

    pub fn pid(&self, key: &str) -> Option<u32> {
        self.running.get(key).map(|l| l.pid)
    }

    fn stop(&mut self, key: &str, logs: &Path) {
        if let Some(pid) = self.external.remove(key) {
            let _ = fs::remove_file(logs.join(format!("{key}.pid")));
            osprobe::kill_tree(pid);
            log_line(&logs.join(format!("{key}.log")), "stopped");
            return;
        }
        let Some(mut live) = self.running.remove(key) else { return };
        osprobe::kill_tree(live.pid);
        let deadline = Instant::now() + Duration::from_secs(5);
        while matches!(live.child.try_wait(), Ok(None)) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = live.child.kill();
        let _ = live.child.wait();
        let _ = fs::remove_file(logs.join(format!("{key}.pid")));
        log_line(&logs.join(format!("{key}.log")), "stopped");
    }

    fn status(&self, key: &str) -> (String, bool) {
        if let Some(live) = self.running.get(key) {
            return (format!("Running · PID {}", live.pid), true);
        }
        if let Some(pid) = self.external.get(key) {
            return (format!("Running from the command line · PID {pid}"), true);
        }
        if let Some(why) = self.failed.get(key) {
            return (format!("Failed · {why}"), false);
        }
        if let Some(at) = self.pending.get(key) {
            let secs = at.saturating_duration_since(Instant::now()).as_secs_f32();
            return (format!("Restarting in {secs:.0} s"), false);
        }
        (String::from("Stopped"), false)
    }
}

/// The live PID in `<key>.pid`, if any.
pub(super) fn live_pid(dir: &Path, key: &str) -> Option<u32> {
    fs::read_to_string(dir.join(format!("{key}.pid"))).ok()?.trim().parse().ok().filter(|pid| osprobe::pid_alive(*pid))
}

impl Drop for SiteProcs {
    /// Closing glint stops every site process; none is left behind.
    fn drop(&mut self) {
        for (_, mut live) in self.running.drain() {
            osprobe::kill_tree(live.pid);
            let _ = live.child.kill();
            let _ = live.child.wait();
        }
    }
}

impl EnvState {
    pub(super) fn site_proc_spawn(&mut self, def: &ProcDef) -> Result<(), String> {
        let site = self.sites.iter().find(|s| s.host == def.host).ok_or_else(|| format!("{} is not a site any more", def.host))?;
        let cwd = framework::project_dir(&site.root);
        let dir = pid_dir(&self.paths);
        fs::create_dir_all(&dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
        let key = def.key();
        let log = dir.join(format!("{key}.log"));
        if cwd.as_os_str().is_empty() {
            return Err(format!("{} has no project folder to run `{}` in", def.host, def.command));
        }
        // A proxy site has no PHP of its own: the active one comes first, as in a terminal.
        let php = site.php_pool().map(str::to_string);
        let line = match &php {
            Some(php) => format!("starting `{}` in {} (PHP {php})", def.command, cwd.display()),
            None => format!("starting `{}` in {}", def.command, cwd.display()),
        };
        log_line(&log, &line);
        let out = OpenOptions::new().create(true).append(true).open(&log).map_err(|e| format!("Could not open {}: {e}", log.display()))?;
        let err = out.try_clone().map_err(|e| format!("Could not open {}: {e}", log.display()))?;
        let path = super::super::prepend_path(&std::env::var_os("PATH").unwrap_or_default(), &self.site_tool_path(site));
        let mut cmd = shell(&def.command);
        cmd.current_dir(&cwd).env("PATH", path).envs(self.tool_env().into_iter().map(|(k, v)| (k, v.into_os_string())));
        let child = run_hidden(&mut cmd)
            .stdin(Stdio::null())
            .stdout(Stdio::from(out))
            .stderr(Stdio::from(err))
            .spawn()
            .map_err(|e| format!("Could not start `{}`: {e}", def.command))?;
        let pid = child.id();
        let _ = fs::write(dir.join(format!("{key}.pid")), pid.to_string());
        self.site_procs.running.insert(key, Live { child, pid, started: Instant::now() });
        Ok(())
    }

    /// Reaps, restarts with backoff, and follows the stack: called every frame from `tick`.
    pub(super) fn site_procs_tick(&mut self, ctx: &egui::Context) {
        let logs = pid_dir(&self.paths);
        let web = self.web_running();
        let now = Instant::now();
        let mut crashed = Vec::new();
        for (key, live) in self.site_procs.running.iter_mut() {
            if let Ok(Some(status)) = live.child.try_wait() {
                crashed.push((key.clone(), status, live.started.elapsed()));
            }
        }
        for (key, status, ran) in crashed {
            let sp = &mut self.site_procs;
            sp.running.remove(&key);
            // `glint env down` removes the pid file before it stops the process: no restart then.
            if !logs.join(format!("{key}.pid")).exists() {
                log_line(&logs.join(format!("{key}.log")), "stopped from the command line");
                sp.held.insert(key);
                continue;
            }
            let _ = fs::remove_file(logs.join(format!("{key}.pid")));
            let recent = sp.restarts.entry(key.clone()).or_default();
            recent.retain(|t| now.duration_since(*t) < Duration::from_secs(60));
            log_line(&logs.join(format!("{key}.log")), &format!("exited ({status}) after {} s", ran.as_secs()));
            if recent.len() >= 5 {
                sp.failed.insert(key.clone(), String::from("exited 5 times within a minute"));
                log_line(&logs.join(format!("{key}.log")), "not restarted again: 5 restarts within a minute");
            } else {
                let wait = sp.unit * (recent.len() as u32 + 1).min(5);
                recent.push(now);
                sp.pending.insert(key, now + wait);
            }
        }
        if !web {
            let auto: Vec<String> = self.site_procs.running.keys().chain(self.site_procs.external.keys()).filter(|k| !self.site_procs.manual.contains(*k)).cloned().collect();
            for key in auto {
                self.site_procs.stop(&key, &logs);
            }
            let manual = self.site_procs.manual.clone();
            self.site_procs.held.clear();
            self.site_procs.failed.retain(|k, _| manual.contains(k));
            self.site_procs.pending.retain(|k, _| manual.contains(k));
        }
        let defs = self.site_procs.defs.clone();
        for def in &defs {
            let key = def.key();
            let sp = &self.site_procs;
            if sp.running.contains_key(&key) || sp.failed.contains_key(&key) || sp.external.contains_key(&key) {
                continue;
            }
            let due = sp.pending.get(&key).is_some_and(|at| *at <= now);
            let auto = web && def.with_site && !sp.held.contains(&key) && !sp.pending.contains_key(&key);
            if due || auto {
                if let Some(pid) = live_pid(&logs, &key) {
                    self.site_procs.external.insert(key, pid);
                    continue;
                }
                self.site_procs.pending.remove(&key);
                if let Err(e) = self.site_proc_spawn(def) {
                    self.site_procs.failed.insert(key, e);
                }
            }
        }
        if !self.site_procs.running.is_empty() || !self.site_procs.pending.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
    }

    /// Every few seconds: forgets external processes that ended; one stopped by `glint env down` stays down.
    pub(super) fn site_procs_sync(&mut self) {
        let logs = pid_dir(&self.paths);
        let sp = &mut self.site_procs;
        let gone: Vec<String> = sp.external.iter().filter(|(_, pid)| !osprobe::pid_alive(**pid)).map(|(k, _)| k.clone()).collect();
        for key in gone {
            sp.external.remove(&key);
            if !logs.join(format!("{key}.pid")).exists() {
                sp.held.insert(key);
            }
        }
    }

    pub(super) fn site_procs_save(&mut self) {
        if let Err(e) = save(&file_path(), &self.site_procs.defs) {
            self.last_error = Some(e);
        }
    }

    fn site_proc_start(&mut self, def: &ProcDef) {
        let key = def.key();
        let sp = &mut self.site_procs;
        sp.held.remove(&key);
        sp.failed.remove(&key);
        sp.pending.remove(&key);
        sp.restarts.remove(&key);
        if !(self.web_running() && def.with_site) {
            self.site_procs.manual.insert(key.clone());
        }
        if let Err(e) = self.site_proc_spawn(def) {
            self.site_procs.failed.insert(key, e);
        }
    }

    fn site_proc_stop(&mut self, def: &ProcDef) {
        let key = def.key();
        let logs = pid_dir(&self.paths);
        self.site_procs.stop(&key, &logs);
        self.site_procs.pending.remove(&key);
        self.site_procs.manual.remove(&key);
        self.site_procs.held.insert(key);
    }

    /// The "Site processes" card under the site list.
    pub(super) fn show_site_procs(&mut self, ui: &mut Ui, p: &Palette) {
        if self.sites.is_empty() {
            return;
        }
        let logs = pid_dir(&self.paths);
        if !self.sites.iter().any(|s| s.host == self.site_procs.add_host) {
            self.site_procs.add_host = self.sites[0].host.clone();
        }
        let hosts: Vec<String> = self.sites.iter().map(|s| s.host.clone()).collect();
        enum Act {
            Start(ProcDef),
            Stop(ProcDef),
            Remove(usize),
            Toggle(usize),
            Add,
        }
        let mut act = None;
        ui.add_space(12.0);
        card(ui, p, |ui| {
            ui.set_width(ui.available_width());
            card_title(ui, "Site processes", "Queue workers, schedulers, Vite: they run in the project folder with the site's PHP and restart after a crash", p);
            if let Some(e) = &self.site_procs.error {
                ui.label(RichText::new(e).color(p.danger).size(11.0));
            }
            ui.add_space(8.0);
            let sp = &mut self.site_procs;
            for (i, def) in sp.defs.iter().enumerate() {
                let key = def.key();
                let (status, running) = sp.status(&key);
                let fill = if running {
                    p.success_fill
                } else if sp.failed.contains_key(&key) {
                    p.danger_fill
                } else if sp.pending.contains_key(&key) {
                    p.warning_fill
                } else {
                    p.idle_fill
                };
                ui.horizontal(|ui| {
                    badge(ui, status.split(" · ").next().unwrap_or(""), fill, p).on_hover_text(&status);
                    ui.label(RichText::new(&def.host).color(p.muted).size(11.0));
                    ui.label(RichText::new(&def.command).color(p.text).font(egui::FontId::monospace(11.5)));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ghost_button(ui, "Remove", Icon::Trash, p).clicked() {
                            act = Some(Act::Remove(i));
                        }
                        let open = sp.log_open.as_deref() == Some(key.as_str());
                        if ghost_button(ui, if open { "Hide log" } else { "Log" }, Icon::FileText, p).clicked() {
                            sp.log_open = if open { None } else { Some(key.clone()) };
                        }
                        if running {
                            if action_button(ui, "Stop", Icon::Close, false, p, true).clicked() {
                                act = Some(Act::Stop(def.clone()));
                            }
                        } else if action_button(ui, "Start", Icon::Play, true, p, true).clicked() {
                            act = Some(Act::Start(def.clone()));
                        }
                        let mut with = def.with_site;
                        if ui.checkbox(&mut with, "with the stack").changed() {
                            act = Some(Act::Toggle(i));
                        }
                    });
                });
                if sp.log_open.as_deref() == Some(key.as_str()) {
                    let file = logs.join(format!("{key}.log"));
                    let text = super::logview::tail_text(&file, 64 * 1024);
                    let lines: Vec<&str> = text.lines().collect();
                    let mut view = lines[lines.len().saturating_sub(200)..].join("\n");
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(file.display().to_string()).color(p.faint).size(10.0));
                        if ghost_button(ui, "Open file", Icon::External, p).clicked() {
                            let _ = open_path(&file);
                        }
                    });
                    egui::ScrollArea::vertical().id_salt(("site-proc-log", i)).max_height(220.0).stick_to_bottom(true).show(ui, |ui| {
                        ui.add(egui::TextEdit::multiline(&mut view).font(egui::FontId::monospace(10.5)).desired_width(f32::INFINITY).interactive(false));
                    });
                    ui.ctx().request_repaint_after(Duration::from_secs(1));
                }
                ui.separator();
            }
            if sp.defs.is_empty() {
                ui.label(RichText::new("No processes yet. A Laravel site usually wants a queue worker and Vite.").color(p.muted).size(11.0));
                ui.add_space(6.0);
            }
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("site-proc-host").selected_text(sp.add_host.clone()).show_ui(ui, |ui| {
                    for host in &hosts {
                        ui.selectable_value(&mut sp.add_host, host.clone(), host);
                    }
                });
                egui::ComboBox::from_id_salt("site-proc-preset").selected_text("Preset").show_ui(ui, |ui| {
                    for (label, command) in PRESETS {
                        if ui.selectable_label(sp.add_command == command, format!("{label}: {command}")).clicked() {
                            sp.add_command = command.to_string();
                        }
                    }
                });
                let edit = ui.add(egui::TextEdit::singleline(&mut sp.add_command).margin(egui::Margin::symmetric(8, 5)).desired_width(280.0).hint_text("custom command, e.g. php artisan horizon"));
                let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if action_button(ui, "Add", Icon::Plus, false, p, !sp.add_command.trim().is_empty()).clicked() || enter {
                    act = Some(Act::Add);
                }
            });
        });
        match act {
            Some(Act::Start(def)) => self.site_proc_start(&def),
            Some(Act::Stop(def)) => self.site_proc_stop(&def),
            Some(Act::Remove(i)) => {
                if let Some(def) = self.site_procs.defs.get(i).cloned() {
                    self.site_procs.stop(&def.key(), &logs);
                    self.site_procs.defs.remove(i);
                    self.site_procs_save();
                }
            }
            Some(Act::Toggle(i)) => {
                if let Some(def) = self.site_procs.defs.get_mut(i) {
                    def.with_site = !def.with_site;
                }
                self.site_procs_save();
            }
            Some(Act::Add) => {
                let def = ProcDef { host: self.site_procs.add_host.clone(), command: self.site_procs.add_command.trim().to_string(), with_site: true };
                if def.command.is_empty() || self.site_procs.defs.iter().any(|d| d.key() == def.key()) {
                    self.last_error = Some(format!("{} already has `{}`", def.host, def.command));
                } else {
                    self.site_procs.defs.push(def);
                    self.site_procs.add_command.clear();
                    self.site_procs_save();
                }
            }
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tsv_roundtrip_and_keys() {
        let path = std::env::temp_dir().join(format!("glint-site-procs-{}.tsv", std::process::id()));
        let defs = vec![
            ProcDef { host: String::from("shop.test"), command: String::from("php artisan queue:work --tries=3"), with_site: true },
            ProcDef { host: String::from("shop.test"), command: String::from("npm run dev\twith tab"), with_site: false },
        ];
        save(&path, &defs).unwrap();
        let (loaded, error) = load(&path);
        assert_eq!((loaded, error), (defs.clone(), None));
        assert_ne!(defs[0].key(), defs[1].key());
        assert!(defs[0].key().starts_with("shop.test-"));
        fs::write(&path, "# glint site processes v1\na.test\tx\t2\n").unwrap();
        assert!(load(&path).1.is_some());
        let _ = fs::remove_file(path);
    }

    /// A `php -r` loop on a scratch stack: starts with the site in the project folder with
    /// the site's PHP, comes back within 5 s after its PHP is killed, stops with the stack and
    /// leaves no process behind. A command that keeps exiting is marked failed after 5 restarts.
    /// A process `glint env up` started is adopted, not doubled; `glint env down` stops it for good.
    #[test]
    #[ignore]
    fn real_cli_started_process() {
        use super::super::scratch;
        use super::super::sites::{Site, Web};
        let (mut env, _) = scratch::env("procs-ext", &[], &[]);
        let app = scratch::root("procs-ext").join("app");
        fs::create_dir_all(&app).unwrap();
        env.sites = vec![Site { host: String::from("ext.test"), root: app, php: String::new(), ssl: false, web: Web::Apache, proxy: None, worker: false }];
        let wait = if cfg!(windows) { "ping -n 60 127.0.0.1 >NUL" } else { "sleep 60" };
        let def = ProcDef { host: String::from("ext.test"), command: String::from(wait), with_site: true };
        let (key, dir, ctx) = (def.key(), pid_dir(&env.paths), egui::Context::default());
        fs::create_dir_all(&dir).unwrap();
        env.site_procs.defs = vec![def.clone()];
        let mut cli = shell(wait).spawn().unwrap();
        fs::write(dir.join(format!("{key}.pid")), cli.id().to_string()).unwrap();
        env.site_procs.manual.insert(key.clone());
        env.site_procs.pending.insert(key.clone(), Instant::now());
        env.site_procs_tick(&ctx);
        assert_eq!(env.site_procs.external.get(&key), Some(&cli.id()), "adopted");
        assert!(env.site_procs.running.is_empty(), "not started twice");
        assert!(env.site_procs.status(&key).0.starts_with("Running from the command line"));
        fs::remove_file(dir.join(format!("{key}.pid"))).unwrap();
        osprobe::kill_tree(cli.id());
        let _ = cli.wait();
        env.site_procs_sync();
        assert!(env.site_procs.external.is_empty() && env.site_procs.held.contains(&key), "down keeps it down");
        env.site_proc_start(&def);
        let pid = env.site_procs.pid(&key).expect("started by the window");
        fs::remove_file(dir.join(format!("{key}.pid"))).unwrap();
        osprobe::kill_tree(pid);
        scratch::wait(&mut env, "reaped", 10, |e| !e.site_procs.running.contains_key(&key));
        for _ in 0..5 {
            env.site_procs_tick(&ctx);
            std::thread::sleep(Duration::from_millis(300));
        }
        assert!(!env.site_procs.running.contains_key(&key) && !env.site_procs.pending.contains_key(&key), "no restart after down");
        println!("adopted PID {}, stopped from the command line twice without a restart", cli.id());
    }

    #[test]
    #[ignore]
    fn real_site_process() {
        use super::super::paths::Kind;
        use super::super::scratch;
        use super::super::sites::{Site, Web};
        let ports = [("apache_http", 18381), ("apache_https", 18743), ("php_port_base", 32000)];
        let (mut env, _) = scratch::env("procs", &ports, &[Kind::Php, Kind::Apache]);
        let app = scratch::root("procs").join("app");
        fs::create_dir_all(app.join("public")).unwrap();
        fs::write(app.join("artisan"), "<?php").unwrap();
        fs::write(app.join("public").join("index.php"), "<?php echo 'ok';").unwrap();
        let php = env.active(Kind::Php).unwrap();
        env.sites = vec![Site { host: String::from("procs.test"), root: app.join("public"), php: php.clone(), ssl: false, web: Web::Apache, proxy: None, worker: false }];
        let def = ProcDef {
            host: String::from("procs.test"),
            command: String::from(r#"php -r "echo 'cwd=', getcwd(), ' php=', PHP_VERSION, ' bin=', PHP_BINARY, PHP_EOL; while (true) { echo 'tick ', time(), PHP_EOL; sleep(1); }""#),
            with_site: true,
        };
        let key = def.key();
        let log = pid_dir(&env.paths).join(format!("{key}.log"));
        let _ = fs::remove_file(&log);
        env.site_procs.defs = vec![def.clone()];
        env.start_web().unwrap();
        let started = Instant::now();
        scratch::wait(&mut env, "process starts with the stack", 20, |e| e.site_procs.is_running(&key));
        let pid1 = env.site_procs.pid(&key).unwrap();
        println!("started with the stack in {} ms, PID {pid1}", started.elapsed().as_millis());
        let t = Instant::now();
        scratch::wait(&mut env, "first ticks", 20, |_| t.elapsed() > Duration::from_millis(2500));
        let text = fs::read_to_string(&log).unwrap();
        let first = text.lines().find(|l| l.starts_with("cwd=")).unwrap_or("").to_string();
        println!("log: {first}");
        assert!(first.contains(&format!("cwd={}", app.display())), "{text}");
        assert!(first.contains(&format!("php={php}")) && first.contains(&env.paths.root.display().to_string()), "{text}");

        // Crash: kill the PHP under the shell wrapper, as Task Manager would.
        let child = osprobe::processes().into_iter().find(|p| p.ppid == pid1 && p.name.to_lowercase().starts_with("php")).expect("php under the wrapper");
        let killed = Instant::now();
        #[cfg(windows)]
        assert!(Command::new("taskkill").args(["/F", "/PID", &child.pid.to_string()]).stdout(Stdio::null()).status().unwrap().success());
        #[cfg(not(windows))]
        assert!(Command::new("kill").args(["-9", &child.pid.to_string()]).status().unwrap().success());
        scratch::wait(&mut env, "restart after the crash", 10, |e| e.site_procs.pid(&key).is_some_and(|p| p != pid1));
        let pid2 = env.site_procs.pid(&key).unwrap();
        println!("killed PHP PID {}; back as PID {pid2} after {} ms", child.pid, killed.elapsed().as_millis());
        assert!(killed.elapsed() <= Duration::from_secs(5));

        // Stops with the stack, nothing left.
        let t = Instant::now();
        scratch::wait(&mut env, "php under the new wrapper", 10, |_| t.elapsed() > Duration::from_millis(1500));
        let php2 = osprobe::processes().into_iter().find(|p| p.ppid == pid2).map(|p| p.pid).expect("php under the new wrapper");
        env.stop_stack();
        scratch::wait(&mut env, "stops with the stack", 10, |e| !e.site_procs.is_running(&key));
        std::thread::sleep(Duration::from_millis(500));
        let left: Vec<u32> = [pid1, pid2, php2, child.pid].into_iter().filter(|p| osprobe::pid_alive(*p)).collect();
        println!("after Stop stack: alive of [{pid1}, {pid2}, {php2}, {}] = {left:?}; log tail: {}", child.pid, fs::read_to_string(&log).unwrap().lines().rev().take(3).collect::<Vec<_>>().join(" | "));
        assert!(left.is_empty());
        assert!(!pid_dir(&env.paths).join(format!("{key}.pid")).exists());

        // Gives up after 5 restarts within a minute.
        let bad = ProcDef { host: String::from("procs.test"), command: String::from(r#"php -r "exit(3);""#), with_site: false };
        env.site_procs.defs.push(bad.clone());
        env.site_procs.unit = Duration::from_millis(100);
        env.site_proc_start(&bad);
        scratch::wait(&mut env, "marked failed", 60, |e| e.site_procs.failed.contains_key(&bad.key()));
        let text = fs::read_to_string(pid_dir(&env.paths).join(format!("{}.log", bad.key()))).unwrap();
        let exits = text.lines().filter(|l| l.contains("exited (exit code: 3)")).count();
        println!("failing command: {exits} exits, status {:?}", env.site_procs.status(&bad.key()).0);
        assert_eq!(exits, 6, "{text}");
        let _ = fs::remove_file(pid_dir(&env.paths).join(format!("{}.log", bad.key())));
    }
}