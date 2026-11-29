use std::process::Command;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use eframe::egui::{self, FontId, Key, RichText, ScrollArea, TextEdit, Ui};

use super::icons::Icon;
use super::theme::Palette;
use super::{card, card_title, ghost_button, primary_button, segment};

const METHODS: [&str; 7] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];
const BODY_LIMIT: usize = 200_000;
const HEADER_LIMIT: usize = 20_000;

struct Response {
    status: String,
    headers: String,
    body: String,
    elapsed: Duration,
}

pub struct ApiState {
    method: &'static str,
    url: String,
    headers: String,
    body: String,
    response: Option<Response>,
    error: Option<String>,
    rx: Option<Receiver<Result<Response, String>>>,
    started: Option<Instant>,
}

impl ApiState {
    pub fn new() -> Self {
        Self {
            method: "GET",
            url: String::new(),
            headers: String::new(),
            body: String::new(),
            response: None,
            error: None,
            rx: None,
            started: None,
        }
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.rx else { return };
        match rx.try_recv() {
            Ok(result) => {
                self.rx = None;
                self.started = None;
                match result {
                    Ok(response) => {
                        self.response = Some(response);
                        self.error = None;
                    }
                    Err(e) => self.error = Some(e),
                }
            }
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
            Err(TryRecvError::Disconnected) => {
                self.rx = None;
                self.started = None;
                self.error = Some(String::from("Request worker stopped"));
            }
        }
    }

    fn send(&mut self) {
        if self.rx.is_some() {
            return;
        }
        let url = self.url.trim().to_string();
        if url.is_empty() {
            self.error = Some(String::from("Enter a URL"));
            return;
        }
        let url = if url.contains("://") {
            url
        } else {
            format!("http://{url}")
        };
        let method = self.method;
        let body = self.body.clone();
        let mut args: Vec<String> = vec![
            "-sS".into(),
            "--compressed".into(),
            "--max-time".into(),
            "30".into(),
            "--max-filesize".into(),
            "10485760".into(),
            "--no-progress-meter".into(),
            "-i".into(),
            "-X".into(),
            method.into(),
        ];
        for line in self.headers.lines() {
            let line = line.trim();
            if !line.is_empty() {
                args.push("-H".into());
                args.push(line.to_string());
            }
        }
        if !body.is_empty() {
            args.push("--data-binary".into());
            args.push(body);
        }
        args.push(url);
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(run_curl(&args));
        });
        self.rx = Some(rx);
        self.started = Some(Instant::now());
        self.error = None;
        self.response = None;
    }

    pub fn show(&mut self, ui: &mut Ui, p: &Palette) {
        let hotkey = ui.ctx().input(|i| i.modifiers.command && i.key_pressed(Key::Enter));
        if hotkey {
            self.send();
        }
        let running = self.rx.is_some();
        card(ui, p, |ui| {
            ui.set_width(ui.available_width());
            card_title(
                ui,
                "HTTP request",
                "Executed by the system curl binary with a 30 second timeout and 10 MiB cap",
                p,
            );
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                for method in METHODS {
                    if segment(ui, method, Icon::Send, self.method == method, p).clicked() {
                        self.method = method;
                    }
                }
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.add(
                    TextEdit::singleline(&mut self.url)
                        .hint_text("https://api.example.com/health")
                        .desired_width(ui.available_width() - 120.0)
                        .font(FontId::monospace(12.0)),
                );
                if primary_button(ui, "Send", Icon::Send, p).clicked() {
                    self.send();
                }
            });
            ui.add_space(10.0);
            ui.columns(2, |columns| {
                columns[0].label(RichText::new("Headers").color(p.muted).size(10.5));
                columns[0].add(
                    TextEdit::multiline(&mut self.headers)
                        .hint_text("Authorization: Bearer …\nContent-Type: application/json")
                        .desired_rows(4)
                        .desired_width(f32::INFINITY)
                        .font(FontId::monospace(11.0)),
                );
                columns[1].label(RichText::new("Body").color(p.muted).size(10.5));
                columns[1].add(
                    TextEdit::multiline(&mut self.body)
                        .hint_text("{\n  \"key\": \"value\"\n}")
                        .desired_rows(4)
                        .desired_width(f32::INFINITY)
                        .font(FontId::monospace(11.0)),
                );
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ghost_button(ui, "Clear", Icon::Close, p).clicked() {
                    self.url.clear();
                    self.headers.clear();
                    self.body.clear();
                    self.response = None;
                    self.error = None;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let hint = if running {
                        "running…"
                    } else {
                        "Ctrl + Enter to send"
                    };
                    ui.label(RichText::new(hint).color(p.faint).size(10.0));
                });
            });
        });

        ui.add_space(12.0);
        if let Some(error) = &self.error {
            card(ui, p, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("Request failed").color(p.danger).size(13.0).strong());
                ui.add_space(4.0);
                ui.label(RichText::new(error).color(p.muted).size(11.5));
            });
            ui.add_space(12.0);
        }
        let Some(response) = &self.response else { return };
        card(ui, p, |ui| {
            ui.set_width(ui.available_width());
            let ok = response
                .status
                .split_whitespace()
                .nth(1)
                .and_then(|s| s.parse::<u16>().ok())
                .map(|code| (200..400).contains(&code))
                .unwrap_or(false);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(&response.status)
                        .color(if ok { p.success } else { p.danger })
                        .size(14.0)
                        .strong(),
                );
                ui.label(
                    RichText::new(format!(
                        "{} ms  ·  {} body bytes",
                        response.elapsed.as_millis(),
                        response.body.len()
                    ))
                    .color(p.faint)
                    .size(10.5),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ghost_button(ui, "Copy body", Icon::Copy, p).clicked() {
                        ui.ctx().copy_text(response.body.clone());
                    }
                });
            });
            ui.add_space(8.0);
            egui::CollapsingHeader::new(RichText::new("Headers").color(p.muted).size(11.5))
                .id_salt("glint-api-headers")
                .show(ui, |ui| {
                    ScrollArea::vertical()
                        .id_salt("glint-api-headers-scroll")
                        .max_height(180.0)
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&response.headers)
                                        .color(p.muted)
                                        .font(FontId::monospace(11.0)),
                                )
                                .selectable(true),
                            );
                        });
                });
            ui.add_space(6.0);
            ui.label(RichText::new("Body").color(p.muted).size(11.5));
            ScrollArea::vertical()
                .id_salt("glint-api-body-scroll")
                .max_height(360.0)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(if response.body.is_empty() {
                                "(empty)"
                            } else {
                                &response.body
                            })
                            .color(p.text)
                            .font(FontId::monospace(11.0)),
                        )
                        .selectable(true),
                    );
                });
        });
    }
}

fn run_curl(args: &[String]) -> Result<Response, String> {
    let started = Instant::now();
    let output = Command::new("curl")
        .args(args)
        .output()
        .map_err(|e| format!("Could not run curl: {e}"))?;
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if !output.status.success() && output.stdout.is_empty() {
        return Err(if stderr.is_empty() {
            format!("curl exited with {}", output.status)
        } else {
            stderr
        });
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let text = text.as_ref();
    let (head, body) = text
        .split_once("\r\n\r\n")
        .or_else(|| text.split_once("\n\n"))
        .unwrap_or((text, ""));
    let mut lines = head.lines();
    let status = lines.next().unwrap_or("HTTP").trim().to_string();
    let headers: String = lines.collect::<Vec<_>>().join("\n");
    Ok(Response {
        status,
        headers: truncate(headers, HEADER_LIMIT),
        body: truncate(body.to_string(), BODY_LIMIT),
        elapsed: started.elapsed(),
    })
}

fn truncate(text: String, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text;
    }
    let mut out: String = text.chars().take(limit).collect();
    out.push_str("\n… truncated");
    out
}
