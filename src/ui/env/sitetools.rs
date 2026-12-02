//! Per-site Mail and Share in the site list. Mail points a Laravel or CodeIgniter 4 `.env` at
//! glint's Mailpit (other projects get the values to paste). Share opens a Cloudflare quick
//! tunnel (`cloudflared tunnel --url`) to the site's web server, shows its public URL, and
//! stops the process tree on Stop, on site delete and when glint exits.

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use eframe::egui::{self, RichText, Ui};

use super::super::icons::Icon;
use super::super::theme::Palette;
use super::super::{action_button, badge, ghost_button, open_path};
use super::framework::{self, Framework};
use super::paths::Kind;
use super::platform::run_hidden;
use super::sites::Site;
use super::{dotenv, osprobe, EnvState};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Mail,
    Share,
}

/// The open Mail or Share panel and the outcome of its last click.
pub struct Open {
    pub host: String,
    pub tool: Tool,
    /// (is an error, text)
    pub note: Option<(bool, String)>,
}

pub enum ToolAction {
    Toggle(String, Tool),
    MailApply(usize),
    StartMailpit,
    InstallMailpit,
    ShareStart(usize),
    ShareStop(String),
}

/// The `.env` keys that send a framework's mail to Mailpit; `None` where glint does not edit.
pub fn mail_keys(fw: Option<Framework>, smtp: u16) -> Option<Vec<(&'static str, String)>> {
    let port = smtp.to_string();
    let s = String::from;
    match fw {
        Some(Framework::Laravel) => Some(vec![
            ("MAIL_MAILER", s("smtp")),
            ("MAIL_HOST", s("127.0.0.1")),
            ("MAIL_PORT", port),
            ("MAIL_USERNAME", s("null")),
            ("MAIL_PASSWORD", s("null")),
            ("MAIL_ENCRYPTION", s("null")),
        ]),
        // CodeIgniter 4 defaults to SMTPCrypto 'tls', which Mailpit refuses: empty turns it off.
        Some(Framework::Ci4) => Some(vec![("email.protocol", s("smtp")), ("email.SMTPHost", s("127.0.0.1")), ("email.SMTPPort", port), ("email.SMTPCrypto", String::new())]),
        _ => None,
    }
}

/// Settings to paste by hand for projects whose mail config glint does not edit.
pub fn paste_lines(fw: Option<Framework>, smtp: u16) -> Vec<String> {
    match fw {
        Some(Framework::Ci3) => vec![
            String::from("application/config/email.php:"),
            String::from("$config['protocol'] = 'smtp';"),
            String::from("$config['smtp_host'] = '127.0.0.1';"),
            format!("$config['smtp_port'] = {smtp};"),
            String::from("$config['smtp_crypto'] = '';"),
        ],
        Some(Framework::WordPress) => vec![
            String::from("In an SMTP plugin (e.g. WP Mail SMTP, \"Other SMTP\"):"),
            format!("SMTP host 127.0.0.1, port {smtp}, encryption none, authentication off"),
        ],
        _ => vec![format!("SMTP host 127.0.0.1, port {smtp}, no encryption, no username or password")],
    }
}

/// Do the mailer, host and port (the first three keys) already point at Mailpit?
pub fn points_at_mailpit(env_text: &str, keys: &[(&'static str, String)]) -> bool {
    keys.iter().take(3).all(|(key, want)| {
        let have = dotenv::get(env_text, key).unwrap_or_default();
        have.eq_ignore_ascii_case(want) || (want == "127.0.0.1" && have.eq_ignore_ascii_case("localhost"))
    })
}

pub fn backup_path(env_file: &Path) -> PathBuf {
    env_file.with_file_name(".env.glint-bak")
}

/// Sets `keys` in `env_file` in place after copying it to `.env.glint-bak`. `Ok(false)`: it
/// already had them. Errors name the file, never its content.
pub fn apply_mail(env_file: &Path, keys: &[(&'static str, String)]) -> Result<bool, String> {
    let text = std::fs::read_to_string(env_file).map_err(|e| format!("Could not read {}: {e}", env_file.display()))?;
    let pairs: Vec<(&str, &str)> = keys.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let new = dotenv::set(&text, &pairs);
    if new == text {
        return Ok(false);
    }
    let bak = backup_path(env_file);
    std::fs::copy(env_file, &bak).map_err(|e| format!("Could not back up {} to {}: {e}", env_file.display(), bak.display()))?;
    std::fs::write(env_file, new).map_err(|e| format!("Could not write {}: {e}", env_file.display()))?;
    Ok(true)
}

/// Laravel's `APP_DEBUG` as `config('app.debug')` reads it.
pub fn debug_on(env_text: &str) -> bool {
    dotenv::get(env_text, "APP_DEBUG").is_some_and(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "" | "false" | "(false)" | "0" | "null" | "(null)" | "empty" | "(empty)"))
}

/// The quick-tunnel command: the site's web server on its local HTTP port, with the site's
/// host name as Host so the right vhost answers.
pub fn tunnel_command(exe: &Path, port: u16, host: &str) -> Command {
    let mut cmd = Command::new(exe);
    cmd.args(["tunnel", "--no-autoupdate", "--url", &format!("http://127.0.0.1:{port}"), "--http-host-header", host]);
    cmd
}

/// The `https://<name>.trycloudflare.com` that cloudflared prints once the tunnel exists
/// (not `api.trycloudflare.com`, which only shows up in errors).
pub fn tunnel_url(line: &str) -> Option<String> {
    line.match_indices("https://").find_map(|(i, _)| {
        let rest = &line[i + 8..];
        let host: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.')).collect();
        let name = host.strip_suffix(".trycloudflare.com")?;
        (!name.is_empty() && !name.contains('.') && name != "api").then(|| format!("https://{host}"))
    })
}

/// A running `cloudflared` and what it printed.
pub struct Tunnel {
    pub host: String,
    child: Child,
    pid: u32,
    rx: Receiver<String>,
    pub url: Option<String>,
    /// Its last lines, for a tunnel that failed.
    pub lines: Vec<String>,
    pub exited: Option<String>,
}

impl Tunnel {
    pub fn spawn(host: &str, mut cmd: Command) -> Result<Self, String> {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // Its own process group, so Stop signals everything it started.
            cmd.process_group(0);
        }
        let mut child = run_hidden(&mut cmd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Could not start cloudflared: {e}"))?;
        let (tx, rx) = mpsc::channel();
        let pipes: [Option<Box<dyn Read + Send>>; 2] = [child.stdout.take().map(|p| Box::new(p) as _), child.stderr.take().map(|p| Box::new(p) as _)];
        for pipe in pipes.into_iter().flatten() {
            let tx = tx.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                    if tx.send(line).is_err() {
                        break;
                    }
                }
            });
        }
        Ok(Self { host: host.to_string(), pid: child.id(), child, rx, url: None, lines: Vec::new(), exited: None })
    }

    pub fn poll(&mut self) {
        while let Ok(line) = self.rx.try_recv() {
            if self.url.is_none() {
                self.url = tunnel_url(&line);
            }
            self.lines.push(line);
            let extra = self.lines.len().saturating_sub(8);
            self.lines.drain(..extra);
        }
        if self.exited.is_none() {
            if let Ok(Some(status)) = self.child.try_wait() {
                self.exited = Some(status.to_string());
            }
        }
    }

    #[cfg(test)]
    pub fn pid(&self) -> u32 {
        self.pid
    }
}

impl Drop for Tunnel {
    /// Stop, site delete and glint exiting all end here: the tunnel closes with its process tree.
    fn drop(&mut self) {
        if self.exited.is_none() {
            osprobe::kill_tree(self.pid);
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            while matches!(self.child.try_wait(), Ok(None)) && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn muted(ui: &mut Ui, p: &Palette, text: impl Into<String>) {
    ui.label(RichText::new(text.into()).color(p.muted).size(11.0));
}

/// The project folder of a site; `None` for a proxy site without one (never the current dir).
fn project(site: &Site) -> Option<PathBuf> {
    (!site.root.as_os_str().is_empty()).then(|| framework::project_dir(&site.root))
}

fn read_env(site: &Site) -> Option<(PathBuf, Option<String>)> {
    let file = project(site)?.join(".env");
    let text = std::fs::read_to_string(&file).ok();
    Some((file, text))
}

impl EnvState {
    /// Polls the tunnels; keeps repainting while one waits for its URL.
    pub(super) fn tunnels_tick(&mut self, ctx: &egui::Context) {
        for t in &mut self.tunnels {
            t.poll();
        }
        if self.tunnels.iter().any(|t| t.url.is_none() && t.exited.is_none()) {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }

    pub(super) fn tunnel(&self, host: &str) -> Option<&Tunnel> {
        self.tunnels.iter().find(|t| t.host == host)
    }

    /// The Mail or Share panel under a site row, when it is the open one.
    pub(super) fn site_tool_ui(&self, ui: &mut Ui, p: &Palette, idx: usize, site: &Site) -> Option<ToolAction> {
        let open = self.site_tool.as_ref().filter(|o| o.host == site.host)?;
        let mut act = None;
        ui.indent(("site-tool", idx), |ui| {
            ui.add_space(4.0);
            match open.tool {
                Tool::Mail => self.mail_panel(ui, p, idx, site, &mut act),
                Tool::Share => self.share_panel(ui, p, idx, site, &mut act),
            }
            if let Some((error, text)) = &open.note {
                ui.label(RichText::new(text).color(if *error { p.danger } else { p.muted }).size(11.0));
            }
            ui.add_space(4.0);
        });
        act
    }

    fn mail_panel(&self, ui: &mut Ui, p: &Palette, idx: usize, site: &Site, act: &mut Option<ToolAction>) {
        let smtp = self.port("mailpit_smtp");
        let ver = self.active(Kind::Mailpit);
        ui.horizontal_wrapped(|ui| match &ver {
            None => {
                muted(ui, p, "Mailpit is not installed.");
                match self.job_status(Kind::Mailpit) {
                    Some(status) => muted(ui, p, format!("Installing {status}")),
                    None if action_button(ui, "Install Mailpit", Icon::Download, false, p, self.job.is_none()).clicked() => *act = Some(ToolAction::InstallMailpit),
                    None => {}
                }
            }
            Some(ver) if !self.version_running(Kind::Mailpit, ver) => {
                muted(ui, p, format!("Mailpit {ver} is installed but not running."));
                if action_button(ui, "Start Mailpit", Icon::Play, true, p, true).clicked() {
                    *act = Some(ToolAction::StartMailpit);
                }
            }
            Some(_) => {
                badge(ui, "Mailpit running", p.success_fill, p);
                muted(ui, p, format!("SMTP 127.0.0.1:{smtp}"));
                if let Some((label, url)) = self.open_url(Kind::Mailpit) {
                    if ghost_button(ui, label, Icon::External, p).clicked() {
                        let _ = open_path(Path::new(&url));
                    }
                }
            }
        });
        let fw = project(site).and_then(|dir| framework::detect(&dir));
        let Some(keys) = mail_keys(fw, smtp) else {
            let name = fw.map_or("This project", Framework::label);
            muted(ui, p, format!("{name}: glint does not edit its mail settings. Set these:"));
            let lines = paste_lines(fw, smtp).join("\n");
            ui.label(RichText::new(&lines).color(p.text).font(egui::FontId::monospace(11.0)));
            if ghost_button(ui, "Copy", Icon::Copy, p).clicked() {
                ui.ctx().copy_text(lines);
            }
            return;
        };
        let Some((file, text)) = read_env(site) else { return };
        let Some(text) = text else {
            ui.label(RichText::new(format!("No {}: copy .env.example to .env first.", file.display())).color(p.warning).size(11.0));
            return;
        };
        let wanted = keys.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("  ");
        ui.horizontal_wrapped(|ui| {
            if points_at_mailpit(&text, &keys) {
                badge(ui, "Sends to Mailpit", p.success_fill, p);
            } else {
                badge(ui, "Not using Mailpit", p.idle_fill, p);
            }
            let changed = {
                let pairs: Vec<(&str, &str)> = keys.iter().map(|(k, v)| (*k, v.as_str())).collect();
                dotenv::set(&text, &pairs) != text
            };
            if action_button(ui, "Send mail to Mailpit", Icon::Send, false, p, changed).clicked() {
                *act = Some(ToolAction::MailApply(idx));
            }
        });
        ui.label(RichText::new(wanted).color(p.text).font(egui::FontId::monospace(10.5)));
        let cache = if fw == Some(Framework::Laravel) { " Run php artisan config:clear if the config is cached." } else { "" };
        ui.label(RichText::new(format!("Changes only these keys in {}; the old file is kept as .env.glint-bak.{cache}", file.display())).color(p.faint).size(10.0));
    }

    fn share_panel(&self, ui: &mut Ui, p: &Palette, idx: usize, site: &Site, act: &mut Option<ToolAction>) {
        if let Some(t) = self.tunnel(&site.host) {
            ui.horizontal_wrapped(|ui| {
                match (&t.url, &t.exited) {
                    (_, Some(status)) => {
                        badge(ui, "Tunnel stopped", p.danger_fill, p);
                        muted(ui, p, format!("cloudflared exited ({status})"));
                    }
                    (Some(url), None) => {
                        badge(ui, "Shared", p.success_fill, p);
                        ui.label(RichText::new(url).color(p.text).font(egui::FontId::monospace(12.0)));
                        if ghost_button(ui, "Copy", Icon::Copy, p).clicked() {
                            ui.ctx().copy_text(url.clone());
                        }
                        if ghost_button(ui, "Open", Icon::External, p).clicked() {
                            let _ = open_path(Path::new(url));
                        }
                    }
                    (None, None) => muted(ui, p, "Starting the tunnel…"),
                }
                let label = if t.exited.is_some() { "Close" } else { "Stop" };
                if action_button(ui, label, Icon::Close, false, p, true).clicked() {
                    *act = Some(ToolAction::ShareStop(site.host.clone()));
                }
            });
            if t.exited.is_some() || t.url.is_none() {
                ui.label(RichText::new(t.lines.join("\n")).color(p.faint).font(egui::FontId::monospace(10.0)));
            }
            return;
        }
        if self.active_exe(Kind::Cloudflared).is_none() {
            muted(ui, p, "cloudflared is not installed. Install it on the Environment page (Tools > cloudflared), then click Share again.");
            return;
        }
        let port = self.web_ports(site.web).0;
        if !self.sup.is_running(site.web.kind().slug()) {
            ui.label(RichText::new(format!("{} is not running: start the stack first, or the link only shows an error.", site.web.label())).color(p.warning).size(11.0));
        }
        let fw = project(site).and_then(|dir| framework::detect(&dir));
        let debug = fw == Some(Framework::Laravel) && read_env(site).and_then(|(_, text)| text).is_some_and(|text| debug_on(&text));
        if debug {
            ui.label(
                RichText::new("APP_DEBUG is on in .env: anyone with the link sees stack traces and environment details on errors. Set APP_DEBUG=false before sharing.")
                    .color(p.danger)
                    .size(11.0),
            );
        }
        muted(ui, p, format!("Anyone with the link reaches {} (127.0.0.1:{port}) through Cloudflare until you stop it.", site.host));
        ui.label(
            RichText::new(format!("APP_URL and asset URLs (Vite, absolute links) still point at http://{}; adjust them if pages load without styles or redirect back.", site.host))
                .color(p.faint)
                .size(10.0),
        );
        if action_button(ui, if debug { "Share anyway" } else { "Start tunnel" }, Icon::Globe, true, p, true).clicked() {
            *act = Some(ToolAction::ShareStart(idx));
        }
    }

    pub(super) fn site_tool_act(&mut self, act: ToolAction) {
        let result = match act {
            ToolAction::Toggle(host, tool) => {
                let same = self.site_tool.as_ref().is_some_and(|o| o.host == host && o.tool == tool);
                self.site_tool = (!same).then_some(Open { host, tool, note: None });
                return;
            }
            ToolAction::InstallMailpit => self.install_latest(Kind::Mailpit).map(|()| None),
            ToolAction::StartMailpit => match self.active(Kind::Mailpit) {
                Some(ver) => self.start_engine(Kind::Mailpit, &ver).map(|()| None),
                None => Err(String::from("Mailpit is not installed")),
            },
            ToolAction::MailApply(idx) => self.mail_apply(idx).map(Some),
            ToolAction::ShareStart(idx) => self.share_start(idx).map(|()| None),
            ToolAction::ShareStop(host) => {
                self.tunnels.retain(|t| t.host != host);
                Ok(None)
            }
        };
        if let Some(open) = self.site_tool.as_mut() {
            open.note = match result {
                Ok(note) => note.map(|n| (false, n)),
                Err(e) => Some((true, e)),
            };
        }
    }

    pub(super) fn mail_apply(&mut self, idx: usize) -> Result<String, String> {
        let site = self.sites.get(idx).ok_or_else(|| String::from("No such site"))?;
        let dir = project(site).ok_or_else(|| format!("{} has no project folder", site.host))?;
        let keys = mail_keys(framework::detect(&dir), self.port("mailpit_smtp")).ok_or_else(|| format!("glint does not edit the mail settings of {}", site.host))?;
        let file = dir.join(".env");
        Ok(if apply_mail(&file, &keys)? {
            format!("{} now sends mail to Mailpit (backup: {})", site.host, backup_path(&file).display())
        } else {
            format!("{} already sends mail to Mailpit", site.host)
        })
    }

    fn share_start(&mut self, idx: usize) -> Result<(), String> {
        let site = self.sites.get(idx).ok_or_else(|| String::from("No such site"))?;
        let exe = self.active_exe(Kind::Cloudflared).ok_or_else(|| String::from("Install cloudflared first (Environment > Tools)"))?;
        let host = site.host.clone();
        let cmd = tunnel_command(&exe, self.web_ports(site.web).0, &host);
        self.tunnels.retain(|t| t.host != host);
        self.tunnels.push(Tunnel::spawn(&host, cmd)?);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// cloudflared's quick-tunnel banner (stderr), in the format it prints.
    const SAMPLE: &str = "2026-12-02T03:04:05Z INF Thank you for trying Cloudflare Tunnel. Doing so, without a Cloudflare account, is a quick way to experiment and try it out. However, be aware that these account-less Tunnels have no uptime guarantee, are subject to the Cloudflare Online Services Terms of Use (https://www.cloudflare.com/website-terms/), and Cloudflare reserves the right to investigate your use of Tunnels for violations of such terms. If you intend to use Tunnels in production you should use a pre-created named tunnel by following: https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/get-started/
2026-12-02T03:04:05Z INF Requesting new quick Tunnel on trycloudflare.com...
2026-12-02T03:04:06Z INF +--------------------------------------------------------------------------------------------+
2026-12-02T03:04:06Z INF |  Your quick Tunnel has been created! Visit it at (it may take some time to be reachable):  |
2026-12-02T03:04:06Z INF |  https://seasonal-deck-organisms-sf.trycloudflare.com                                      |
2026-12-02T03:04:06Z INF +--------------------------------------------------------------------------------------------+
2026-12-02T03:04:06Z INF Version 2026.11.2 (Checksum 1234)
2026-12-02T03:04:07Z INF Registered tunnel connection connIndex=0 connection=abcd event=0 ip=198.41.200.13 location=sin01 protocol=quic";

    #[test]
    fn parses_tunnel_url() {
        let urls: Vec<String> = SAMPLE.lines().filter_map(tunnel_url).collect();
        assert_eq!(urls, ["https://seasonal-deck-organisms-sf.trycloudflare.com"]);
        for line in [
            "ERR failed to request quick Tunnel: Post \"https://api.trycloudflare.com/tunnel\": dial tcp: lookup api.trycloudflare.com: no such host",
            "INF Requesting new quick Tunnel on trycloudflare.com...",
            "https://a.b.trycloudflare.com",
            "http://plain.trycloudflare.com",
        ] {
            assert_eq!(tunnel_url(line), None, "{line}");
        }
    }

    #[test]
    fn tunnel_command_line() {
        let cmd = tunnel_command(Path::new("D:/g/apps/cloudflared-2026.11.2/cloudflared.exe"), 8081, "shop.test");
        let args: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args, ["tunnel", "--no-autoupdate", "--url", "http://127.0.0.1:8081", "--http-host-header", "shop.test"]);
        assert!(cmd.get_program().to_string_lossy().ends_with("cloudflared.exe"));
    }

    #[test]
    fn mail_settings_per_framework() {
        assert!(paste_lines(Some(Framework::Ci3), 1025).iter().any(|l| l == "$config['smtp_port'] = 1025;"));
        let laravel = mail_keys(Some(Framework::Laravel), 1025).unwrap();
        let env = "APP_DEBUG=(true)\nMAIL_MAILER=smtp\nMAIL_HOST=localhost\nMAIL_PORT=1025\n";
        assert!(points_at_mailpit(env, &laravel) && debug_on(env));
        assert!(!points_at_mailpit("MAIL_MAILER=smtp\nMAIL_HOST=127.0.0.1\nMAIL_PORT=2525\n", &laravel));
        assert!(!debug_on("APP_DEBUG=false\n") && !debug_on("") && debug_on("APP_DEBUG=1"));
        let ci4 = mail_keys(Some(Framework::Ci4), 2025).unwrap();
        assert!(points_at_mailpit("email.protocol = smtp\nemail.SMTPHost = 127.0.0.1\nemail.SMTPPort = 2025\n", &ci4));
        for fw in [Some(Framework::Ci3), Some(Framework::WordPress), Some(Framework::Php), None] {
            assert!(mail_keys(fw, 1025).is_none());
            assert!(paste_lines(fw, 1025).iter().any(|l| l.contains("1025")));
        }
    }

    #[test]
    fn mail_apply_backs_up_and_keeps_secrets() {
        let dir = std::env::temp_dir().join(format!("glint-mail-apply-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(".env");
        let before = "APP_KEY=base64:topsecret\r\nMAIL_MAILER=log\r\nMAIL_PASSWORD=\"hunter2\"\r\n";
        std::fs::write(&file, before).unwrap();
        let keys = mail_keys(Some(Framework::Laravel), 1025).unwrap();
        assert!(apply_mail(&file, &keys).unwrap());
        let after = std::fs::read_to_string(&file).unwrap();
        assert_eq!(after, "APP_KEY=base64:topsecret\r\nMAIL_MAILER=smtp\r\nMAIL_PASSWORD=null\r\nMAIL_HOST=127.0.0.1\r\nMAIL_PORT=1025\r\nMAIL_USERNAME=null\r\nMAIL_ENCRYPTION=null\r\n");
        assert_eq!(std::fs::read_to_string(backup_path(&file)).unwrap(), before);
        // A second click finds nothing to change and keeps the first backup.
        assert!(!apply_mail(&file, &keys).unwrap());
        assert_eq!(std::fs::read_to_string(backup_path(&file)).unwrap(), before);
        let err = apply_mail(&dir.join("missing").join(".env"), &keys).unwrap_err();
        assert!(err.starts_with("Could not read") && !err.contains("topsecret"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A stand-in for cloudflared that prints the banner and waits: the URL is read from its
    /// stderr, and dropping the tunnel (Stop) ends the whole process tree.
    #[test]
    fn tunnel_reads_url_and_stops_tree() {
        let line = "2026-12-02T03:04:06Z INF  https://seasonal-deck-organisms-sf.trycloudflare.com";
        #[cfg(windows)]
        let cmd = {
            let mut c = Command::new("cmd");
            c.args(["/D", "/C", &format!("echo {line} 1>&2 & ping -n 60 127.0.0.1 >NUL")]);
            c
        };
        #[cfg(not(windows))]
        let cmd = {
            let mut c = Command::new("sh");
            c.args(["-c", &format!("echo '{line}' >&2; sleep 60 & wait")]);
            c
        };
        let mut t = Tunnel::spawn("shop.test", cmd).unwrap();
        let pid = t.pid();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while t.url.is_none() {
            assert!(std::time::Instant::now() < deadline, "no URL: {:?}", t.lines);
            std::thread::sleep(Duration::from_millis(50));
            t.poll();
        }
        assert_eq!(t.url.as_deref(), Some("https://seasonal-deck-organisms-sf.trycloudflare.com"));
        let kids: Vec<u32> = osprobe::processes().into_iter().filter(|p| p.ppid == pid).map(|p| p.pid).collect();
        assert!(t.exited.is_none() && !kids.is_empty(), "the waiting child runs under the shell");
        drop(t);
        std::thread::sleep(Duration::from_millis(300));
        let left: Vec<u32> = std::iter::once(pid).chain(kids).filter(|p| osprobe::pid_alive(*p)).collect();
        assert!(left.is_empty(), "left behind: {left:?}");
    }

    /// Reads one SMTP reply (all its lines), returns its code.
    fn reply(r: &mut impl BufRead) -> String {
        loop {
            let mut line = String::new();
            r.read_line(&mut line).unwrap();
            if line.len() < 4 || line.as_bytes()[3] != b'-' {
                return line.get(..3).unwrap_or("").to_string();
            }
        }
    }

    /// A tiny SMTP client: one mail, the reply code of every step.
    fn send_mail(host: &str, port: u16, subject: &str) -> Vec<String> {
        use std::io::Write;
        let mut w = std::net::TcpStream::connect((host, port)).unwrap();
        w.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut r = BufReader::new(w.try_clone().unwrap());
        let mut codes = vec![reply(&mut r)];
        let msg = format!("From: app@shop.test\r\nTo: dev@example.test\r\nSubject: {subject}\r\n\r\nhello from the shop.test .env\r\n.");
        for cmd in ["EHLO shop.test", "MAIL FROM:<app@shop.test>", "RCPT TO:<dev@example.test>", "DATA", &msg, "QUIT"] {
            write!(w, "{cmd}\r\n").unwrap();
            codes.push(reply(&mut r));
        }
        codes
    }

    fn http_get(port: u16, path: &str) -> String {
        use std::io::Write;
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    }

    /// Mail for real on a scratch root (`%TEMP%\glint-share\mail`, APPDATA/LOCALAPPDATA there):
    /// Mailpit installed through glint's install code and started from the Mail panel, a
    /// Laravel-like `.env` pointed at it, then a mail sent over SMTP to the host and port read
    /// back from that `.env` shows up in Mailpit's `/api/v1/messages`. The Mail and Share panels
    /// are laid out headlessly. cloudflared is installed and asked for `--version` only: no tunnel.
    #[test]
    #[ignore]
    fn real_mailpit_site() {
        use super::super::super::config::{config_dir, Settings};
        use super::super::super::services::port_open;
        use super::super::scratch;
        use super::super::sites::Web;
        let temp = scratch::root("x").parent().and_then(Path::parent).unwrap().to_path_buf();
        let root = temp.join("glint-share").join("mail");
        let config = root.join("config");
        std::fs::create_dir_all(&config).unwrap();
        for var in ["APPDATA", "LOCALAPPDATA", "XDG_CONFIG_HOME", "XDG_DATA_HOME"] {
            std::env::set_var(var, &config);
        }
        let mut settings = Settings::default();
        settings.env_root = root.join("data").display().to_string();
        settings.env_autostart = false;
        let (smtp, ui_port) = (12125, 18125);
        settings.set_port("mailpit_smtp", smtp);
        settings.set_port("mailpit_ui", ui_port);
        let mut env = EnvState::load(&settings);
        assert!(env.paths.root.starts_with(&root) && config_dir().starts_with(&root));
        for kind in [Kind::Mailpit, Kind::Cloudflared] {
            if env.active(kind).is_none() {
                env.install_latest(kind).unwrap();
                scratch::wait(&mut env, kind.label(), 900, |e| e.job.is_none());
                assert!(env.last_error.is_none(), "{:?}", env.last_error);
            }
            println!("{} {} installed at {}", kind.label(), env.active(kind).unwrap(), env.active_exe(kind).unwrap().display());
        }

        let app = root.join("shop");
        std::fs::create_dir_all(app.join("public")).unwrap();
        std::fs::write(app.join("artisan"), "<?php").unwrap();
        std::fs::write(app.join("public").join("index.php"), "<?php echo 'ok';").unwrap();
        let before = "APP_NAME=Shop\r\nAPP_KEY=base64:c2NyYXRjaC1rZXk=\r\nAPP_DEBUG=true\r\n\r\n# mail goes to the provider\r\nMAIL_MAILER=log\r\nMAIL_HOST=\"smtp.mailtrap.io\"\r\nMAIL_PORT=2525\r\nMAIL_PASSWORD=\"scratch pw\" # rotate\r\nMAIL_FROM_ADDRESS=\"app@shop.test\"\r\n";
        let file = app.join(".env");
        std::fs::write(&file, before).unwrap();
        let _ = std::fs::remove_file(backup_path(&file));
        env.sites = vec![Site { host: String::from("shop.test"), root: app.join("public"), php: String::from("8.4"), ssl: false, web: Web::Apache, proxy: None, worker: false }];

        let ctx = egui::Context::default();
        super::super::super::theme::install_fonts(&ctx);
        let p = Palette::from_settings(&settings);
        let page = |env: &mut EnvState| {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| env.show_sites(ui, &p));
            });
            out.textures_delta.clear();
            let texts: Vec<String> = out
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                    _ => None,
                })
                .collect();
            texts.join("\n")
        };

        // Mail panel: Mailpit stopped, then started from the panel; then the .env is pointed at it.
        env.site_tool_act(ToolAction::Toggle(String::from("shop.test"), Tool::Mail));
        let text = page(&mut env);
        for needle in ["is installed but not running", "Start Mailpit", "Not using Mailpit", "Send mail to Mailpit"] {
            assert!(text.contains(needle), "lacks {needle}: {text}");
        }
        env.site_tool_act(ToolAction::StartMailpit);
        let ver = env.active(Kind::Mailpit).unwrap();
        scratch::wait(&mut env, "Mailpit ports", 30, |_| port_open(smtp) && port_open(ui_port));
        env.site_tool_act(ToolAction::MailApply(0));
        let text = page(&mut env);
        println!("mail panel note: {:?}", env.site_tool.as_ref().and_then(|o| o.note.clone()));
        for needle in ["Mailpit running", "Open inbox", "Sends to Mailpit", "now sends mail to Mailpit", "MAIL_HOST=127.0.0.1"] {
            assert!(text.contains(needle), "lacks {needle}: {text}");
        }
        assert!(!text.contains("scratch pw") && !text.contains("c2NyYXRjaC1rZXk"), "a secret reached the screen");

        let after = std::fs::read_to_string(&file).unwrap();
        assert_eq!(std::fs::read_to_string(backup_path(&file)).unwrap(), before);
        let others = |t: &str| t.split("\r\n").filter(|l| !l.starts_with("MAIL_") || l.starts_with("MAIL_FROM")).map(str::to_string).collect::<Vec<_>>();
        assert_eq!(others(&after), others(before), "other lines, comments and order stay");
        assert!(after.contains("MAIL_PASSWORD=null # rotate\r\n") && after.matches('\n').count() == after.matches("\r\n").count(), "CRLF kept");
        let host = dotenv::get(&after, "MAIL_HOST").unwrap();
        let port: u16 = dotenv::get(&after, "MAIL_PORT").unwrap().parse().unwrap();
        println!(
            ".env now: MAIL_MAILER={:?} MAIL_HOST={host} MAIL_PORT={port} MAIL_USERNAME={:?} MAIL_ENCRYPTION={:?}; backup equals the original",
            dotenv::get(&after, "MAIL_MAILER"),
            dotenv::get(&after, "MAIL_USERNAME"),
            dotenv::get(&after, "MAIL_ENCRYPTION")
        );

        let subject = format!("glint share mail check {}", std::process::id());
        let codes = send_mail(&host, port, &subject);
        println!("SMTP replies: {}", codes.join(" "));
        assert_eq!(codes, ["220", "250", "250", "250", "354", "250", "221"]);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let api = loop {
            let api = http_get(ui_port, "/api/v1/messages");
            if api.contains(&subject) || std::time::Instant::now() > deadline {
                break api;
            }
            std::thread::sleep(Duration::from_millis(200));
        };
        let total = api.split("\"total\":").nth(1).and_then(|s| s.split(',').next()).unwrap_or("?").to_string();
        println!("Mailpit /api/v1/messages has the subject: {}; total {total}; inbox button: {:?}", api.contains(&subject), env.open_url(Kind::Mailpit));
        assert!(api.contains(&subject), "{api}");

        // Share panel: the warnings and the start button, from glint's cloudflared. No tunnel.
        env.site_tool_act(ToolAction::Toggle(String::from("shop.test"), Tool::Share));
        let text = page(&mut env);
        for needle in ["APP_DEBUG is on", "Share anyway", "Apache is not running", "APP_URL and asset URLs"] {
            assert!(text.contains(needle), "lacks {needle}: {text}");
        }
        let exe = env.active_exe(Kind::Cloudflared).unwrap();
        let cmd = tunnel_command(&exe, env.web_ports(Web::Apache).0, "shop.test");
        let args: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        println!("Share would run: {} {}", cmd.get_program().to_string_lossy(), args.join(" "));
        let out = run_hidden(&mut Command::new(&exe)).arg("--version").output().unwrap();
        let version = String::from_utf8_lossy(&out.stdout).trim().to_string();
        println!("cloudflared --version: {version}");
        assert!(version.contains("cloudflared version"), "{version}");
        assert!(env.tunnels.is_empty());

        env.stop_engine(Kind::Mailpit, &ver);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while port_open(smtp) && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(!env.version_running(Kind::Mailpit, &ver) && !port_open(smtp));
        println!("Mailpit stopped");
    }
}
