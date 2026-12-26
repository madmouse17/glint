//! Programs outside glint that hold a port glint's services need (Laragon, XAMPP, FService...),
//! found on a worker and named above every page. A known stack gets a Stop button that stops
//! only that stack's control panel and servers, its database cleanly first.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use eframe::egui::{self, RichText, Ui};

use super::super::icons::Icon;
use super::super::theme::{Glass, Palette};
use super::super::{action_button, ghost_button};
use super::engines;
use super::osprobe::{self, Proc};
use super::paths::Kind;
use super::platform::run_hidden;
use super::sites::Web;
use super::{doctor, EnvState};

/// A local stack glint replaces: the folders its programs run from and its control panel.
pub struct Stack {
    pub name: &'static str,
    dirs: &'static [&'static str],
    managers: &'static [&'static str],
}

const STACKS: [Stack; 6] = [
    Stack { name: "Laragon", dirs: &["laragon"], managers: &["laragon"] },
    Stack { name: "XAMPP", dirs: &["xampp", "lampp"], managers: &["xampp-control", "manager-osx", "manager-linux-x64.run", "manager-linux.run"] },
    Stack { name: "WampServer", dirs: &["wamp64", "wamp"], managers: &["wampmanager"] },
    Stack { name: "FlyEnv", dirs: &["flyenv", "flyenv.app", "phpwebstudy", "phpwebstudy.app", "phpwebstudy-data"], managers: &["flyenv", "phpwebstudy"] },
    Stack { name: "Laravel Herd", dirs: &["herd", "herd.app"], managers: &["herd"] },
    Stack { name: "MAMP", dirs: &["mamp", "mamp pro", "mamp.app", "mamp pro.app"], managers: &["mamp", "mamp pro"] },
];

/// The servers of a stack that Stop ends; its terminal, editor or HeidiSQL are left alone.
const SERVERS: [&str; 12] = ["httpd", "apache", "nginx", "caddy", "mysqld", "mariadbd", "php-cgi", "php-fpm", "redis-server", "memcached", "mailpit", "postgres"];

fn is_db(stem: &str) -> bool {
    matches!(stem, "mysqld" | "mariadbd")
}

/// The known stack a program runs from, by the folders of its path.
pub fn stack_of(exe: &Path) -> Option<&'static Stack> {
    let path = exe.to_string_lossy().replace('\\', "/").to_lowercase();
    let mut dirs: Vec<&str> = path.split('/').collect();
    dirs.pop();
    STACKS.iter().find(|s| dirs.iter().any(|d| s.dirs.contains(d)))
}

/// One program outside glint listening on a port a glint service needs.
#[derive(Clone, Debug, PartialEq)]
pub struct Blocker {
    /// The service whose port it holds ("Apache", "PHP 8.3.30").
    pub service: String,
    pub port: u16,
    /// 0 when the OS does not say which process listens.
    pub pid: u32,
    pub name: String,
    pub stack: Option<&'static str>,
}

/// Every (service, port) some process other than glint's listens on.
pub fn find(ports: &[(String, u16)], listeners: &[(u16, u32)], procs: &[Proc], ours: &dyn Fn(u32) -> bool) -> Vec<Blocker> {
    let mut out: Vec<Blocker> = Vec::new();
    for (service, port) in ports {
        for (_, pid) in listeners.iter().filter(|(p, pid)| p == port && !ours(*pid)) {
            if out.iter().any(|b| b.port == *port && b.pid == *pid) {
                continue;
            }
            let proc = procs.iter().find(|p| p.pid == *pid);
            let name = match proc {
                Some(p) => p.name.clone(),
                None if *pid == 0 => String::from("another program"),
                None => String::from("a program"),
            };
            let stack = proc.and_then(|p| p.exe.as_deref()).and_then(stack_of).map(|s| s.name);
            out.push(Blocker { service: service.clone(), port: *port, pid: *pid, name, stack });
        }
    }
    out
}

/// "a", "a and b", "a, b and c".
fn and_list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn push_new<T: PartialEq>(list: &mut Vec<T>, item: T) {
    if !list.contains(&item) {
        list.push(item);
    }
}

/// One sentence per holder, and the stack its Stop button stops:
/// "Ports 80, 443 (Apache) and 3306 (MySQL) are held by Laragon (httpd.exe, mysqld.exe)."
pub fn lines(list: &[Blocker]) -> Vec<(String, Option<&'static str>)> {
    let mut holders: Vec<(String, Option<&'static str>)> = Vec::new();
    for b in list {
        push_new(&mut holders, (b.stack.map(String::from).unwrap_or_else(|| b.name.clone()), b.stack));
    }
    holders
        .into_iter()
        .map(|(holder, stack)| {
            let mine: Vec<&Blocker> = list.iter().filter(|b| b.stack == stack && (stack.is_some() || b.name == holder)).collect();
            let mut services: Vec<&str> = Vec::new();
            let mut names: Vec<String> = Vec::new();
            let mut pids: Vec<String> = Vec::new();
            for b in &mine {
                push_new(&mut services, b.service.as_str());
                push_new(&mut names, b.name.clone());
                if b.pid != 0 {
                    push_new(&mut pids, b.pid.to_string());
                }
            }
            let mut count = 0;
            let parts: Vec<String> = services
                .iter()
                .map(|service| {
                    let mut ports: Vec<String> = Vec::new();
                    for b in mine.iter().filter(|b| b.service == *service) {
                        push_new(&mut ports, b.port.to_string());
                    }
                    count += ports.len();
                    format!("{} ({service})", ports.join(", "))
                })
                .collect();
            let (noun, verb) = if count == 1 { ("Port", "is") } else { ("Ports", "are") };
            let who = match stack {
                Some(name) => format!("{name} ({})", names.join(", ")),
                None if pids.is_empty() => holder,
                None => format!("{holder} (PID {})", pids.join(", ")),
            };
            (format!("{noun} {} {verb} held by {who}.", and_list(&parts)), stack)
        })
        .collect()
}

/// What Stop does, one process at a time, in this order.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// The control panel, alone: it must not restart the servers or take them down hard.
    Quit { pid: u32, name: String },
    /// `mysqladmin shutdown` from `bin` over TCP on `port`; killed only if still alive after.
    Shutdown { pid: u32, name: String, bin: PathBuf, port: u16 },
    /// A server and its workers.
    Kill { pid: u32, name: String },
}

/// Stop for `stack`: control panel, then databases, then the other servers. Never a process
/// from glint's `apps`, never a program of the stack that is not a server.
pub fn stop_plan(stack: &str, procs: &[Proc], listeners: &[(u16, u32)], apps: &Path) -> Vec<Step> {
    let mine: Vec<&Proc> = procs
        .iter()
        .filter(|p| p.exe.as_deref().is_some_and(|e| !doctor::under(e, apps) && stack_of(e).is_some_and(|s| s.name == stack)))
        .collect();
    let managers = STACKS.iter().find(|s| s.name == stack).map_or(&[][..], |s| s.managers);
    let mut quit = Vec::new();
    let mut dbs = Vec::new();
    let mut rest = Vec::new();
    for p in mine {
        let stem = doctor::stem(&p.name);
        let (pid, name) = (p.pid, p.name.clone());
        if managers.contains(&stem.as_str()) {
            quit.push(Step::Quit { pid, name });
        } else if is_db(&stem) {
            // The classic port; the X protocol (33060) sits above it.
            let port = listeners.iter().filter(|(_, l)| *l == pid).map(|(port, _)| *port).min();
            let bin = p.exe.as_deref().and_then(Path::parent).map(Path::to_path_buf);
            dbs.push(match (port, bin) {
                (Some(port), Some(bin)) => Step::Shutdown { pid, name, bin, port },
                _ => Step::Kill { pid, name },
            });
        } else if SERVERS.contains(&stem.as_str()) {
            rest.push(Step::Kill { pid, name });
        }
    }
    quit.into_iter().chain(dbs).chain(rest).collect()
}

/// `mysqladmin ... -u root shutdown` (no password); true when it was accepted.
fn shutdown(bin: &Path, port: u16) -> bool {
    let exe = |name: &str| bin.join(if cfg!(windows) { format!("{name}.exe") } else { name.to_string() });
    let Some(admin) = [exe("mysqladmin"), exe("mariadb-admin")].into_iter().find(|p| p.is_file()) else { return false };
    let mut cmd = Command::new(admin);
    run_hidden(&mut cmd)
        .args(["--protocol=tcp", "-h", "127.0.0.1", "-P", &port.to_string(), "-u", "root", "--connect-timeout=5", "shutdown"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Runs a plan; the toast text.
fn run_plan(stack: &str, plan: &[Step]) -> String {
    if plan.is_empty() {
        return format!("No {stack} server is running any more");
    }
    let mut killed = Vec::new();
    for step in plan {
        match step {
            Step::Quit { pid, .. } => osprobe::kill(*pid, false),
            Step::Shutdown { pid, name, bin, port } => {
                let until = Instant::now() + Duration::from_secs(20);
                let clean = shutdown(bin, *port) && {
                    while osprobe::pid_alive(*pid) && Instant::now() < until {
                        std::thread::sleep(Duration::from_millis(500));
                    }
                    !osprobe::pid_alive(*pid)
                };
                if !clean {
                    osprobe::kill_tree(*pid);
                    killed.push(name.clone());
                }
            }
            Step::Kill { pid, .. } => osprobe::kill_tree(*pid),
        }
    }
    let left = osprobe::processes();
    let alive: Vec<String> = plan
        .iter()
        .filter_map(|s| match s {
            Step::Quit { pid, name } | Step::Shutdown { pid, name, .. } | Step::Kill { pid, name } => left.iter().any(|p| p.pid == *pid).then(|| format!("{name} (PID {pid})")),
        })
        .collect();
    if !alive.is_empty() {
        return format!("{stack}: could not stop {}; quit {stack} yourself (it may run as administrator)", alive.join(", "));
    }
    if killed.is_empty() {
        format!("{stack} stopped")
    } else {
        format!("{stack} stopped; {} did not shut down cleanly and was ended", killed.join(", "))
    }
}

#[derive(Default)]
pub struct Blockers {
    pub list: Vec<Blocker>,
    rx: Option<Receiver<Vec<Blocker>>>,
    /// When the next check runs; none is due while nothing is blocked.
    due: Option<Instant>,
    /// The stack being stopped, and the result to come.
    stop: Option<(&'static str, Receiver<String>)>,
}

/// Why the Dashboard's sites do not open.
#[derive(Debug, PartialEq)]
pub enum Reason {
    /// A blocker holds a port of a service they need: the blocker banner says who.
    Held,
    Down(String),
}

/// `down`: (service, ports) the sites need that is not running; `held`: ports blockers hold.
pub fn site_reason(down: &[(String, Vec<u16>)], held: &[u16]) -> Option<Reason> {
    if down.is_empty() {
        return None;
    }
    if down.iter().any(|(_, ports)| ports.iter().any(|p| held.contains(p))) {
        return Some(Reason::Held);
    }
    let names: Vec<String> = down.iter().map(|(n, _)| n.clone()).collect();
    let verb = if names.len() == 1 { "is" } else { "are" };
    Some(Reason::Down(format!("Your sites can't be opened: {} {verb} not running.", and_list(&names))))
}

pub enum Click {
    Stop(&'static str),
    Ports,
}

/// The blocker banner; `stopping`: the stack whose Stop runs.
pub fn banner_ui(ui: &mut Ui, p: &Palette, title: Option<&str>, lines: &[(String, Option<&'static str>)], stopping: Option<&str>) -> Option<Click> {
    let mut click = None;
    p.banner(p.danger_fill).show_glass(ui, p, |ui| {
        ui.set_width(ui.available_width());
        if let Some(title) = title {
            ui.label(RichText::new(title).color(p.text).font(super::super::theme::bold(12.5)));
        }
        for (text, _) in lines {
            ui.add(egui::Label::new(RichText::new(text).color(p.text).size(11.0)).wrap());
        }
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            let mut stacks: Vec<&'static str> = Vec::new();
            for stack in lines.iter().filter_map(|(_, s)| *s) {
                push_new(&mut stacks, stack);
            }
            for stack in stacks {
                if stopping == Some(stack) {
                    action_button(ui, &format!("Stopping {stack}…"), Icon::Close, true, p, false);
                } else if action_button(ui, &format!("Stop {stack}"), Icon::Close, true, p, stopping.is_none())
                    .on_hover_text(format!("Quits {stack}'s control panel, shuts its MySQL down cleanly, then ends its other servers. Nothing else is touched."))
                    .clicked()
                {
                    click = Some(Click::Stop(stack));
                }
            }
            if ghost_button(ui, "Change ports", Icon::Settings, p).clicked() {
                click = Some(Click::Ports);
            }
        });
    });
    ui.add_space(10.0);
    click
}

impl EnvState {
    /// Checks again `after` from now (an earlier request wins).
    pub(super) fn recheck_ports(&mut self, after: Duration) {
        let at = Instant::now() + after;
        self.blockers.due = Some(self.blockers.due.map_or(at, |due| due.min(at)));
    }

    /// (service, port) of every installed service that joins the stack, and the PHP pools of the sites.
    fn needed_ports(&self) -> Vec<(String, u16)> {
        let mut out = Vec::new();
        for (engine, port) in engines::ports() {
            if port.key != engines::PHP_BASE && self.is_installed(engine.kind) && self.uses(engine.slug) {
                out.push((engine.label.to_string(), self.port(port.key)));
            }
        }
        for ver in self.site_pools() {
            for port in self.php_ports(&ver) {
                out.push((format!("PHP {ver}"), port));
            }
        }
        out
    }

    fn site_pools(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for ver in self.sites.iter().filter_map(|s| s.php_pool()) {
            push_new(&mut out, ver.to_string());
        }
        out
    }

    /// Runs a due check on a worker, and takes the results of checks and stops.
    pub(super) fn blockers_tick(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.blockers.rx {
            match rx.try_recv() {
                Ok(list) => {
                    self.blockers.rx = None;
                    if !list.is_empty() {
                        self.recheck_ports(Duration::from_secs(10));
                    }
                    self.blockers.list = list;
                }
                Err(TryRecvError::Disconnected) => self.blockers.rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some((_, rx)) = &self.blockers.stop {
            match rx.try_recv() {
                Ok(text) => {
                    self.blockers.stop = None;
                    self.toasts.push(text);
                    self.recheck_ports(Duration::ZERO);
                }
                Err(TryRecvError::Disconnected) => self.blockers.stop = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        let now = Instant::now();
        if self.blockers.rx.is_none() && self.blockers.stop.is_none() && self.blockers.due.is_some_and(|d| d <= now) {
            self.blockers.due = None;
            let ports = self.needed_ports();
            let (pid_dirs, apps) = (vec![self.paths.logs(), super::siteprocs::pid_dir(&self.paths)], self.paths.root.join("apps"));
            let (tx, rx) = mpsc::channel();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let procs = osprobe::processes();
                let mut listeners = osprobe::listeners();
                // Something listens, but the OS does not say who (another user's process). An
                // empty list means the tool failed: glint's own servers would look foreign then.
                let known = !listeners.is_empty();
                for (_, port) in ports.iter().filter(|_| known) {
                    if !listeners.iter().any(|(p, _)| p == port) && super::super::services::port_open(*port) {
                        listeners.push((*port, 0));
                    }
                }
                let live = doctor::live_pids(&pid_dirs, &procs);
                let ours = doctor::ours(&live, &apps, &procs);
                let _ = tx.send(find(&ports, &listeners, &procs, &|pid| pid != 0 && ours(pid)));
                ctx.request_repaint();
            });
            self.blockers.rx = Some(rx);
        }
        if self.blockers.rx.is_some() || self.blockers.stop.is_some() {
            ctx.request_repaint_after(Duration::from_millis(250));
        } else if let Some(due) = self.blockers.due {
            ctx.request_repaint_after(due.saturating_duration_since(now));
        }
    }

    fn stop_stack_of(&mut self, stack: &'static str, ctx: &egui::Context) {
        if self.blockers.stop.is_some() {
            return;
        }
        let apps = self.paths.root.join("apps");
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            // Read again now: the banner's list may be seconds old.
            let plan = stop_plan(stack, &osprobe::processes(), &osprobe::listeners(), &apps);
            let _ = tx.send(run_plan(stack, &plan));
            ctx.request_repaint();
        });
        self.blockers.stop = Some((stack, rx));
    }

    /// Services the sites need that are not running: (label, ports).
    fn sites_down(&self) -> Vec<(String, Vec<u16>)> {
        let mut out = Vec::new();
        for web in Web::ALL {
            if self.sites.iter().any(|s| s.web == web) && !self.sup.is_running(web.kind().slug()) {
                let (http, https) = self.web_ports(web);
                out.push((web.label().to_string(), vec![http, https]));
            }
        }
        for ver in self.site_pools() {
            if !self.version_running(Kind::Php, &ver) {
                out.push((format!("PHP {ver}"), self.php_ports(&ver)));
            }
        }
        out
    }

    fn reason(&self) -> Option<Reason> {
        if self.instance.other.is_some() {
            return None;
        }
        let held: Vec<u16> = self.blockers.list.iter().map(|b| b.port).collect();
        site_reason(&self.sites_down(), &held)
    }

    /// The app-wide banner of programs holding glint's ports; true when "Change ports" was clicked.
    pub fn blocker_banner(&mut self, ui: &mut Ui, p: &Palette, dashboard: bool) -> bool {
        if self.blockers.list.is_empty() {
            return false;
        }
        let title = (dashboard && self.reason() == Some(Reason::Held)).then_some("Your sites can't be opened");
        let stopping = self.blockers.stop.as_ref().map(|(s, _)| *s);
        match banner_ui(ui, p, title, &lines(&self.blockers.list), stopping) {
            Some(Click::Stop(stack)) => {
                self.stop_stack_of(stack, ui.ctx());
                false
            }
            Some(Click::Ports) => true,
            None => false,
        }
    }

    /// Dashboard: the server or PHP pool the sites need is down (and no blocker explains it).
    /// True when "Install" was clicked: Start cannot help while a web server the sites use is
    /// not installed, and the Environment page installs it.
    pub fn sites_banner(&mut self, ui: &mut Ui, p: &Palette) -> bool {
        let Some(Reason::Down(mut text)) = self.reason() else { return false };
        let missing: Vec<String> =
            Web::ALL.into_iter().filter(|w| self.sites.iter().any(|s| s.web == *w) && !self.is_installed(w.kind())).map(|w| w.label().to_string()).collect();
        let (label, icon) = if missing.is_empty() { ("Start", Icon::Play) } else { ("Install", Icon::Download) };
        if !missing.is_empty() {
            text = format!("Your sites can't be opened: {} {} not installed.", and_list(&missing), if missing.len() == 1 { "is" } else { "are" });
        }
        let mut clicked = false;
        p.banner(p.warning_fill).show_glass(ui, p, |ui| {
            ui.set_width(ui.available_width());
            ui.add(egui::Label::new(RichText::new(&text).color(p.text).size(11.0)).wrap());
            ui.add_space(4.0);
            clicked = action_button(ui, label, icon, true, p, true).clicked();
        });
        ui.add_space(10.0);
        if clicked && missing.is_empty() {
            if let Err(e) = self.start_stack() {
                self.last_error = Some(e);
            }
        }
        clicked && !missing.is_empty()
    }

    /// True while any site serves HTTPS (the Dashboard then shows the CA banner).
    pub fn any_ssl_site(&self) -> bool {
        self.sites.iter().any(|s| s.ssl)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn procs() -> Vec<Proc> {
        osprobe::parse_process_lines(
            // Forward slashes: `Path::parent` splits them on every OS.
            "100\t1\tlaragon.exe\tD:/laragon/laragon.exe\n\
             200\t100\thttpd.exe\tD:/laragon/bin/apache/httpd-2.4/bin/httpd.exe\n\
             201\t200\thttpd.exe\tD:/laragon/bin/apache/httpd-2.4/bin/httpd.exe\n\
             300\t100\tmysqld.exe\tD:/laragon/bin/mysql/mysql-8.4/bin/mysqld.exe\n\
             400\t100\tmailpit.exe\tD:/laragon/bin/mailpit/mailpit.exe\n\
             500\t100\tcmd.exe\tD:/laragon/bin/cmder/vendor/cmd.exe\n\
             600\t1\tFService.exe\tC:/Program Files/EasyLink/FService.exe\n\
             700\t1\thttpd.exe\tC:/Users/me/AppData/Local/glint/apps/apache-2.4/bin/httpd.exe\n\
             800\t1\tnginx.exe\tC:/Users/me/.config/herd/bin/nginx.exe\n",
        )
    }

    #[test]
    fn stacks_from_paths() {
        let name = |p: &str| stack_of(Path::new(p)).map(|s| s.name);
        assert_eq!(name(r"D:\laragon\bin\apache\httpd-2.4\bin\httpd.exe"), Some("Laragon"));
        assert_eq!(name(r"C:\Laragon\laragon.exe"), Some("Laragon"));
        assert_eq!(name(r"C:\xampp\mysql\bin\mysqld.exe"), Some("XAMPP"));
        assert_eq!(name("/opt/lampp/bin/httpd"), Some("XAMPP"));
        assert_eq!(name(r"C:\wamp64\bin\apache\apache2.4.62\bin\httpd.exe"), Some("WampServer"));
        assert_eq!(name(r"C:\Program Files\PhpWebStudy-Data\app\nginx\nginx.exe"), Some("FlyEnv"));
        assert_eq!(name("/Applications/FlyEnv.app/Contents/MacOS/FlyEnv"), Some("FlyEnv"));
        assert_eq!(name(r"C:\Users\me\.config\herd\bin\nginx.exe"), Some("Laravel Herd"));
        assert_eq!(name("/Applications/Herd.app/Contents/MacOS/Herd"), Some("Laravel Herd"));
        assert_eq!(name("/Applications/MAMP/Library/bin/mysqld"), Some("MAMP"));
        assert_eq!(name(r"C:\MAMP\bin\apache\bin\httpd.exe"), Some("MAMP"));
        // The file name alone never counts, nor a folder that merely contains the word.
        assert_eq!(name(r"C:\tools\laragon.exe"), None);
        assert_eq!(name(r"C:\Program Files\EasyLink\FService.exe"), None);
        assert_eq!(name(r"D:\my-laragon-notes\httpd.exe"), None);
    }

    #[test]
    fn blockers_grouped_by_holder() {
        let procs = procs();
        let listeners = vec![(80, 200), (443, 200), (3306, 300), (33060, 300), (8080, 600), (8088, 700), (1025, 400), (6379, 0)];
        let ports: Vec<(String, u16)> = [("Apache", 80), ("Apache", 443), ("MySQL", 3306), ("Apache", 8080), ("Nginx", 8088), ("Mailpit", 1025), ("Redis", 6379)].iter().map(|(s, p)| (s.to_string(), *p)).collect();
        let ours = |pid: u32| pid == 700;
        let list = find(&ports, &listeners, &procs, &ours);
        assert!(list.iter().all(|b| b.pid != 700), "glint's own Apache is no blocker: {list:?}");
        let lines = lines(&list);
        assert_eq!(
            lines,
            vec![
                (String::from("Ports 80, 443 (Apache), 3306 (MySQL) and 1025 (Mailpit) are held by Laragon (httpd.exe, mysqld.exe, mailpit.exe)."), Some("Laragon")),
                (String::from("Port 8080 (Apache) is held by FService.exe (PID 600)."), None),
                (String::from("Port 6379 (Redis) is held by another program."), None),
            ]
        );
    }

    #[test]
    fn stop_plan_order() {
        let procs = procs();
        let listeners = vec![(80, 200), (33060, 300), (3306, 300)];
        let apps = PathBuf::from("C:/Users/me/AppData/Local/glint/apps");
        let plan = stop_plan("Laragon", &procs, &listeners, &apps);
        assert_eq!(
            plan,
            vec![
                Step::Quit { pid: 100, name: "laragon.exe".into() },
                Step::Shutdown { pid: 300, name: "mysqld.exe".into(), bin: PathBuf::from("D:/laragon/bin/mysql/mysql-8.4/bin"), port: 3306 },
                Step::Kill { pid: 200, name: "httpd.exe".into() },
                Step::Kill { pid: 201, name: "httpd.exe".into() },
                Step::Kill { pid: 400, name: "mailpit.exe".into() },
            ],
            "cmder (500), FService (600), glint's Apache (700) and Herd (800) are never in it"
        );
        // A database that does not listen on TCP cannot be asked: it is ended, still before the rest.
        let plan = stop_plan("Laragon", &procs, &[], &apps);
        assert_eq!(plan[1], Step::Kill { pid: 300, name: "mysqld.exe".into() });
        // A stack inside glint's own apps folder is never touched.
        assert!(stop_plan("Laragon", &procs, &listeners, Path::new("D:/laragon")).is_empty());
        assert_eq!(stop_plan("Laravel Herd", &procs, &listeners, &apps), vec![Step::Kill { pid: 800, name: "nginx.exe".into() }]);
    }

    #[test]
    fn dashboard_reason() {
        assert_eq!(site_reason(&[], &[80]), None);
        let apache = (String::from("Apache"), vec![80, 443]);
        let php = (String::from("PHP 8.3.30"), vec![9100, 9101]);
        assert_eq!(site_reason(&[apache.clone()], &[]), Some(Reason::Down(String::from("Your sites can't be opened: Apache is not running."))));
        assert_eq!(site_reason(&[apache.clone(), php.clone()], &[3306]), Some(Reason::Down(String::from("Your sites can't be opened: Apache and PHP 8.3.30 are not running."))));
        assert_eq!(site_reason(&[apache, php], &[9101]), Some(Reason::Held));
    }

    /// Both banners render headlessly and stay inside a narrow page.
    #[test]
    fn banners_fit_width() {
        let ctx = egui::Context::default();
        let settings = super::super::super::config::Settings::default();
        super::super::super::theme::install_fonts(&ctx);
        super::super::super::theme::apply(&ctx, &settings);
        let p = Palette::from_settings(&settings);
        let procs = procs();
        let list = find(&[(String::from("Apache"), 80), (String::from("MySQL"), 3306), (String::from("Apache"), 8080)], &[(80, 200), (3306, 300), (8080, 600)], &procs, &|_| false);
        let lines = lines(&list);
        for width in [420.0f32, 900.0] {
            let input = || egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 600.0))), ..Default::default() };
            let (mut right, mut text) = (0.0f32, String::new());
            for _ in 0..3 {
                // The page's own margins, as `App::body` draws every page.
                let mut out = ctx.run_ui(input(), |ui| {
                    egui::Frame::new().inner_margin(egui::Margin { left: 22, right: 22, top: 18, bottom: 22 }).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        banner_ui(ui, &p, Some("Your sites can't be opened"), &lines, None);
                        banner_ui(ui, &p, None, &lines, Some("Laragon"));
                    });
                });
                out.textures_delta.clear();
                right = out.shapes.iter().map(|s| s.shape.visual_bounding_rect().right()).filter(|x| x.is_finite()).fold(0.0, f32::max);
                text = out.shapes.iter().filter_map(|s| match &s.shape { egui::epaint::Shape::Text(t) => Some(t.galley.job.text.clone()), _ => None }).collect::<Vec<_>>().join("\n");
            }
            assert!(right <= width + 0.5, "width {width}: content reaches {right}");
            for want in ["Your sites can't be opened", "held by Laragon", "FService.exe", "Stop Laragon", "Stopping Laragon…", "Change ports"] {
                assert!(text.contains(want), "width {width}: {want} missing in {text}");
            }
        }
    }
}
