use std::env;
use std::fs;
use std::path::PathBuf;

use eframe::egui::{self, Align, Align2, FontId, Layout, RichText, Sense, Ui, Vec2};

use super::config::home_dir;
use super::icons::{self, Icon};
use super::theme::Palette;
use super::{card, card_title, ghost_button};

const CLIENTS: &[(&str, &str)] = &[
    ("Claude Code", "claude"),
    ("Codex", "codex"),
    ("GitHub Copilot CLI", "copilot"),
    ("Gemini CLI", "gemini"),
    ("OpenCode", "opencode"),
    ("Kimi", "kimi"),
    ("Hermes", "hermes"),
    ("Ollama", "ollama"),
    ("n8n", "n8n"),
    ("OpenClaw", "openclaw"),
    ("Antigravity CLI", "antigravity"),
];

pub struct Client {
    pub label: &'static str,
    pub command: &'static str,
    pub path: Option<PathBuf>,
}

pub struct McpFile {
    pub label: &'static str,
    pub path: PathBuf,
    pub found: bool,
    pub servers: Option<usize>,
    pub error: Option<String>,
}

pub struct AiState {
    pub clients: Vec<Client>,
    pub mcps: Vec<McpFile>,
}

pub enum AiAction {
    Refresh,
    Open(PathBuf),
}

impl AiState {
    pub fn scan() -> Self {
        let home = home_dir();
        let mut clients = Vec::with_capacity(CLIENTS.len());
        for (label, command) in CLIENTS {
            clients.push(Client {
                label,
                command,
                path: which(command),
            });
        }
        let candidates: [(&'static str, PathBuf); 6] = [
            ("Claude Code", home.join(".claude.json")),
            ("Claude Desktop", claude_desktop_config(&home)),
            ("Codex", home.join(".codex/config.toml")),
            ("Cursor", home.join(".cursor/mcp.json")),
            (
                "OpenCode",
                home.join(".config/opencode/opencode.json"),
            ),
            (
                "GitHub Copilot CLI",
                home.join(".config/github-copilot/mcp.json"),
            ),
        ];
        let mut mcps = Vec::with_capacity(candidates.len());
        for (label, path) in candidates {
            let found = path.is_file();
            let mut servers = None;
            let mut error = None;
            if found {
                match fs::read_to_string(&path) {
                    Ok(text) => {
                        if path.extension().and_then(|e| e.to_str()) == Some("toml") {
                            servers = Some(
                                text.lines()
                                    .filter(|l| l.trim_start().starts_with("[mcp_servers."))
                                    .count(),
                            );
                        } else {
                            match serde_json::from_str::<serde_json::Value>(&text) {
                                Ok(value) => servers = json_servers(&value),
                                Err(e) => error = Some(e.to_string()),
                            }
                        }
                    }
                    Err(e) => error = Some(e.to_string()),
                }
            }
            mcps.push(McpFile {
                label,
                path,
                found,
                servers,
                error,
            });
        }
        Self { clients, mcps }
    }

    pub fn available(&self) -> usize {
        self.clients.iter().filter(|c| c.path.is_some()).count()
    }

    pub fn configs_found(&self) -> usize {
        self.mcps.iter().filter(|m| m.found).count()
    }

    pub fn total_servers(&self) -> usize {
        self.mcps.iter().filter_map(|m| m.servers).sum()
    }

    pub fn show(&mut self, ui: &mut Ui, p: &Palette) -> Option<AiAction> {
        let mut action = None;
        let width = (ui.available_width() - 36.0) / 4.0;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            super::stat_card(
                ui,
                width,
                Icon::Cpu,
                "CLI clients",
                &format!("{} / {}", self.available(), self.clients.len()),
                "found on PATH",
                p,
            );
            super::stat_card(
                ui,
                width,
                Icon::Settings,
                "MCP configs",
                &format!("{} / {}", self.configs_found(), self.mcps.len()),
                "known locations",
                p,
            );
            super::stat_card(
                ui,
                width,
                Icon::Layers,
                "MCP servers",
                &self.total_servers().to_string(),
                "declared in configs",
                p,
            );
            super::stat_card(
                ui,
                width,
                Icon::Info,
                "Runtime",
                "inventory",
                "nothing is started here",
                p,
            );
        });
        ui.add_space(12.0);

        card(ui, p, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    card_title(
                        ui,
                        "Coding clients",
                        "Executables discovered on PATH; glint never launches them",
                        p,
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ghost_button(ui, "Rescan", Icon::Refresh, p).clicked() {
                        action = Some(AiAction::Refresh);
                    }
                });
            });
            ui.add_space(8.0);
            for client in &self.clients {
                client_row(ui, client, p);
            }
        });

        ui.add_space(12.0);
        card(ui, p, |ui| {
            ui.set_width(ui.available_width());
            card_title(
                ui,
                "MCP configuration",
                "Server entries read from each client's config file",
                p,
            );
            ui.add_space(8.0);
            for mcp in &self.mcps {
                if mcp_row(ui, mcp, p) {
                    action = Some(AiAction::Open(mcp.path.clone()));
                }
            }
            ui.add_space(10.0);
            ui.label(
                RichText::new(
                    "Counts are declared entries only. glint does not host an MCP server and does not connect to these clients.",
                )
                .color(p.faint)
                .size(10.5),
            );
        });
        action
    }
}

fn client_row(ui: &mut Ui, client: &Client, p: &Palette) {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::hover());
    if response.hovered() {
        ui.painter().rect_filled(rect, egui::CornerRadius::same(6), p.hover);
    }
    let found = client.path.is_some();
    let color = if found { p.success } else { p.faint };
    ui.painter().circle_filled(
        egui::pos2(rect.left() + 10.0, rect.center().y),
        3.0,
        color,
    );
    ui.painter().text(
        egui::pos2(rect.left() + 22.0, rect.center().y),
        Align2::LEFT_CENTER,
        client.label,
        FontId::proportional(12.0),
        p.text,
    );
    let status = if found { "Available" } else { "Not installed" };
    ui.painter().text(
        egui::pos2(rect.right() - 10.0, rect.center().y),
        Align2::RIGHT_CENTER,
        status,
        FontId::proportional(10.5),
        color,
    );
    if let Some(path) = &client.path {
        let mid = rect.center().x + 70.0;
        let clipped = ui.painter().layout(
            path.display().to_string(),
            FontId::monospace(9.5),
            p.faint,
            (rect.width() * 0.42).max(60.0),
        );
        ui.painter().galley(
            egui::pos2(mid, rect.center().y - clipped.size().y / 2.0),
            clipped,
            p.faint,
        );
    } else {
        let mid = rect.center().x + 70.0;
        ui.painter().text(
            egui::pos2(mid, rect.center().y),
            Align2::LEFT_CENTER,
            client.command,
            FontId::monospace(9.5),
            p.faint,
        );
    }
}

fn mcp_row(ui: &mut Ui, mcp: &McpFile, p: &Palette) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 38.0), Sense::click());
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(6), p.hover);
    }
    icons::paint(
        ui.painter(),
        egui::Rect::from_center_size(
            egui::pos2(rect.left() + 14.0, rect.center().y),
            Vec2::splat(14.0),
        ),
        Icon::Settings,
        if mcp.found { p.accent } else { p.faint },
        1.35,
    );
    ui.painter().text(
        egui::pos2(rect.left() + 28.0, rect.center().y),
        Align2::LEFT_CENTER,
        mcp.label,
        FontId::proportional(12.0),
        p.text,
    );
    let status = match (&mcp.error, mcp.servers, mcp.found) {
        (Some(_), _, _) => "parse error".to_string(),
        (None, Some(n), _) => format!("{n} server{}", if n == 1 { "" } else { "s" }),
        (None, None, true) => "no server key".to_string(),
        (None, None, false) => "not found".to_string(),
    };
    let color = if mcp.error.is_some() {
        p.danger
    } else if mcp.found {
        p.muted
    } else {
        p.faint
    };
    ui.painter().text(
        egui::pos2(rect.right() - 26.0, rect.center().y),
        Align2::RIGHT_CENTER,
        status,
        FontId::proportional(10.0),
        color,
    );
    icons::paint(
        ui.painter(),
        egui::Rect::from_center_size(
            egui::pos2(rect.right() - 10.0, rect.center().y),
            Vec2::splat(11.0),
        ),
        Icon::External,
        p.faint,
        1.2,
    );
    let path_text = mcp.path.display().to_string();
    let clipped = ui.painter().layout(
        path_text,
        FontId::monospace(9.5),
        p.faint,
        (rect.width() * 0.46).max(80.0),
    );
    ui.painter().galley(
        egui::pos2(
            rect.left() + rect.width() * 0.36,
            rect.center().y - clipped.size().y / 2.0,
        ),
        clipped,
        p.faint,
    );
    if mcp.found {
        response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
    } else {
        false
    }
}

fn json_servers(value: &serde_json::Value) -> Option<usize> {
    let root = value.as_object()?;
    if let Some(servers) = root.get("mcpServers").and_then(|v| v.as_object()) {
        return Some(servers.len());
    }
    if let Some(mcp) = root.get("mcp").and_then(|v| v.as_object()) {
        if let Some(servers) = mcp.get("servers").and_then(|v| v.as_object()) {
            return Some(servers.len());
        }
        return Some(mcp.keys().filter(|k| k.as_str() != "$schema").count());
    }
    None
}

fn claude_desktop_config(home: &std::path::Path) -> PathBuf {
    #[cfg(windows)]
    if let Some(appdata) = env::var_os("APPDATA") {
        return PathBuf::from(appdata).join("Claude").join("claude_desktop_config.json");
    }
    #[cfg(target_os = "macos")]
    return home.join("Library/Application Support/Claude/claude_desktop_config.json");
    #[allow(unreachable_code)]
    home.join(".config/claude/claude_desktop_config.json")
}

pub(crate) fn which(command: &str) -> Option<PathBuf> {
    let path = env::var_os("PATH")?;
    for dir in env::split_paths(&path) {
        let candidate = dir.join(command);
        if candidate.is_file() {
            return Some(candidate);
        }
        #[cfg(windows)]
        for ext in ["exe", "cmd", "bat", "ps1"] {
            let candidate = dir.join(format!("{command}.{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}
