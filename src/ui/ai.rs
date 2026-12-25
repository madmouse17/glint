use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use eframe::egui::{self, Align, Align2, FontId, Layout, RichText, Sense, Ui, Vec2};
use serde_json::{json, Value};

use super::config::home_dir;
use super::icons::{self, Icon};
use super::theme::Palette;
use super::{action_button, badge, card, card_title, ghost_button};

const CLIENTS: &[(&str, &str)] = &[
    ("Claude Code", "claude"),
    ("Codex", "codex"),
    ("GitHub Copilot CLI", "copilot"),
    ("Gemini CLI", "gemini"),
    ("OpenCode", "opencode"),
    ("Oh My Pi", "omp"),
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
    /// `mcpServers.glint` is declared.
    pub glint: bool,
}

pub struct AiState {
    pub clients: Vec<Client>,
    pub mcps: Vec<McpFile>,
    /// This glint, which clients start as `<exe> env mcp`.
    pub exe: Option<PathBuf>,
}

pub enum AiAction {
    Refresh,
    Open(PathBuf),
    /// Add (true) or remove glint's server in this client's JSON config.
    Mcp(&'static str, bool),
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
        let candidates: [(&'static str, PathBuf); 7] = [
            ("Claude Code", home.join(".claude.json")),
            ("Claude Desktop", claude_desktop_config(&home)),
            ("Codex", home.join(".codex/config.toml")),
            ("Cursor", home.join(".cursor/mcp.json")),
            ("Oh My Pi", omp_config(&home)),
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
            let mut glint = false;
            if found {
                match fs::read_to_string(&path) {
                    Ok(text) => {
                        if path.extension().and_then(|e| e.to_str()) == Some("toml") {
                            servers = Some(
                                text.lines()
                                    .filter(|l| l.trim_start().starts_with("[mcp_servers."))
                                    .count(),
                            );
                            glint = text.lines().any(|l| l.trim() == "[mcp_servers.glint]");
                        } else {
                            match serde_json::from_str::<serde_json::Value>(&text) {
                                Ok(value) => {
                                    servers = json_servers(&value);
                                    glint = value["mcpServers"]["glint"].is_object();
                                }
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
                glint,
            });
        }
        Self { clients, mcps, exe: super::env::platform::self_exe().ok() }
    }

    fn config(&self, label: &str) -> Option<&McpFile> {
        self.mcps.iter().find(|m| m.label == label)
    }

    /// The config file of the client with this label.
    pub fn config_path(&self, label: &str) -> Option<PathBuf> {
        self.config(label).map(|m| m.path.clone())
    }

    /// glint's own MCP server: the command line, Claude Desktop, Cursor and Oh My Pi (edited
    /// here: each reads `mcpServers` from a JSON file), Claude Code and Codex (a command to run: each
    /// rewrites its own config while it runs, so an edit from here could be lost or clobber it).
    fn glint_server(&self, ui: &mut Ui, p: &Palette) -> Option<AiAction> {
        let mut action = None;
        card_title(ui, "Connect an AI client to glint", "glint's MCP server lets Claude, Cursor, Codex or Oh My Pi check status, start services, read logs and create databases", p);
        ui.add_space(8.0);
        let Some(exe) = &self.exe else {
            ui.label(RichText::new("The glint executable was not found, so there is no command to register.").color(p.danger).size(11.0));
            return None;
        };
        let line = format!("\"{}\" env mcp", exe.display());
        let has = |client: &str| self.config(client).map(|m| m.glint);
        let file = |client: &str| self.config(client).map(|m| m.path.display().to_string()).unwrap_or_default();
        // Shown for a client that runs a command: add it, or remove it once it is there.
        let command = |client: &str, add: String, remove: &str| if has(client) == Some(true) { remove.to_string() } else { add };
        let rows: [(&'static str, String, Option<bool>, bool); 6] = [
            ("Command", line.clone(), None, false),
            ("Claude Desktop", file("Claude Desktop"), has("Claude Desktop"), true),
            ("Cursor", file("Cursor"), has("Cursor"), true),
            ("Oh My Pi", file("Oh My Pi"), has("Oh My Pi"), true),
            ("Claude Code", command("Claude Code", format!("claude mcp add --scope user glint -- {line}"), "claude mcp remove --scope user glint"), has("Claude Code"), false),
            ("Codex", command("Codex", format!("codex mcp add glint -- {line}"), "codex mcp remove glint"), has("Codex"), false),
        ];
        for (label, text, added, one_click) in rows {
            ui.horizontal(|ui| {
                ui.add_sized([120.0, 24.0], egui::Label::new(RichText::new(label).color(p.text).strong().size(12.0)));
                if let Some(added) = added {
                    badge(ui, if added { "added" } else { "not added" }, if added { p.success_fill } else { p.idle_fill }, p);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if one_click {
                        let added = added == Some(true);
                        if action_button(ui, if added { "Remove" } else { "Add" }, if added { Icon::Trash } else { Icon::Plus }, !added, p, true).clicked() {
                            action = Some(AiAction::Mcp(label, !added));
                        }
                    } else if ghost_button(ui, "Copy", Icon::Copy, p).on_hover_text("Copy, then run it in a terminal").clicked() {
                        ui.ctx().copy_text(text.clone());
                    }
                    ui.add(egui::Label::new(RichText::new(&text).monospace().size(10.0).color(p.muted)).truncate());
                });
            });
        }
        ui.add_space(6.0);
        ui.label(
            RichText::new(
                "Add writes glint into that client's mcpServers and keeps a .bak copy of its file; restart the client to load it. Claude Code and Codex rewrite their own config while they run, so for those glint gives you the command: Copy it and run it in a terminal.",
            )
            .color(p.faint)
            .size(10.5),
        );
        action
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
            if let Some(a) = self.glint_server(ui, p) {
                action = Some(a);
            }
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
                    "Counts are declared entries only. glint does not connect to these clients; they start glint's server themselves.",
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
        ui.painter().rect_filled(rect, egui::CornerRadius::same(10), p.hover);
    }
    let found = client.path.is_some();
    ui.painter().text(
        egui::pos2(rect.left() + 10.0, rect.center().y),
        Align2::LEFT_CENTER,
        client.label,
        super::theme::bold(12.5),
        p.text,
    );
    let (status, fill) = if found { ("Available", p.success_fill) } else { ("Not installed", p.idle_fill) };
    super::paint_badge(ui.painter(), egui::pos2(rect.right() - 6.0, rect.center().y), status, fill, p);
    if let Some(path) = &client.path {
        let mid = rect.left() + 190.0;
        let clipped = ui.painter().layout(
            path.display().to_string(),
            FontId::monospace(9.5),
            p.faint,
            (rect.right() - mid - 110.0).max(60.0),
        );
        ui.painter().galley(
            egui::pos2(mid, rect.center().y - clipped.size().y / 2.0),
            clipped,
            p.faint,
        );
    } else {
        let mid = rect.left() + 190.0;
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
            .rect_filled(rect, egui::CornerRadius::same(10), p.hover);
    }
    icons::paint(
        ui.painter(),
        egui::Rect::from_center_size(
            egui::pos2(rect.left() + 14.0, rect.center().y),
            Vec2::splat(14.0),
        ),
        Icon::Settings,
        if mcp.found { p.accent_text } else { p.faint },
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

/// What a client runs to start glint's MCP server.
pub fn glint_entry(exe: &Path) -> Value {
    json!({"command": exe.display().to_string(), "args": ["env", "mcp"]})
}

/// Adds (`Some`) or removes (`None`) `mcpServers.glint` in a JSON config, keeping every other
/// key and server. An existing file is copied to `<file>.bak` first; one that does not parse
/// is left alone.
pub fn set_glint_server(path: &Path, entry: Option<Value>) -> Result<(), String> {
    let text = match fs::read_to_string(path) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("could not read {}: {e}", path.display())),
    };
    let mut root: Value = match text.as_deref().map(str::trim) {
        None | Some("") => json!({}),
        Some(text) => serde_json::from_str(text).map_err(|e| format!("{} is not valid JSON ({e}); it was not changed", path.display()))?,
    };
    let servers = root
        .as_object_mut()
        .ok_or_else(|| format!("{} is not a JSON object; it was not changed", path.display()))?
        .entry("mcpServers")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| format!("mcpServers in {} is not an object; it was not changed", path.display()))?;
    match entry {
        Some(entry) => {
            servers.insert(String::from("glint"), entry);
        }
        None if servers.remove("glint").is_none() => return Ok(()),
        None => {}
    }
    if text.is_some() {
        let mut bak = path.as_os_str().to_owned();
        bak.push(".bak");
        fs::copy(path, &bak).map_err(|e| format!("could not back up {}: {e}", path.display()))?;
    } else if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".glint-tmp");
    let pretty = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
    fs::write(&tmp, pretty + "\n").map_err(|e| format!("could not write {}: {e}", path.display()))?;
    fs::rename(&tmp, path).map_err(|e| format!("could not replace {}: {e}", path.display()))
}

/// omp's user `mcp.json`: in the default profile's agent folder, which `PI_CODING_AGENT_DIR` moves.
fn omp_config(home: &std::path::Path) -> PathBuf {
    env::var_os("PI_CODING_AGENT_DIR").map(PathBuf::from).unwrap_or_else(|| home.join(".omp/agent")).join("mcp.json")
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

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = env::temp_dir().join("glint-mcp").join(format!("{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Other servers and keys stay, the old file goes to .bak, removing twice is a no-op.
    #[test]
    fn desktop_config_merge() {
        let dir = scratch("merge");
        let file = dir.join("Claude").join("claude_desktop_config.json");
        let entry = glint_entry(Path::new("C:\\Program Files\\glint\\glint.exe"));
        set_glint_server(&file, Some(entry.clone())).unwrap();
        let fresh: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(fresh, json!({"mcpServers": {"glint": entry}}));
        let mut bak = file.as_os_str().to_owned();
        bak.push(".bak");
        assert!(!Path::new(&bak).exists(), "no .bak for a new file");

        let before = r#"{"globalShortcut":"Ctrl+Space","mcpServers":{"fs":{"command":"npx","args":["-y","fs"]},"glint":{"command":"old"}}}"#;
        fs::write(&file, before).unwrap();
        set_glint_server(&file, Some(entry.clone())).unwrap();
        let merged: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(merged["globalShortcut"], "Ctrl+Space");
        assert_eq!(merged["mcpServers"]["fs"], json!({"command": "npx", "args": ["-y", "fs"]}));
        assert_eq!(merged["mcpServers"]["glint"], entry);
        assert_eq!(fs::read_to_string(&bak).unwrap(), before);

        set_glint_server(&file, None).unwrap();
        let removed: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(removed["mcpServers"], json!({"fs": {"command": "npx", "args": ["-y", "fs"]}}));
        let after = fs::read_to_string(&file).unwrap();
        set_glint_server(&file, None).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), after, "nothing to remove: untouched");

        fs::write(&file, "{broken").unwrap();
        assert!(set_glint_server(&file, Some(entry.clone())).unwrap_err().contains("not valid JSON"));
        assert_eq!(fs::read_to_string(&file).unwrap(), "{broken");
        fs::write(&file, r#"{"mcpServers":[]}"#).unwrap();
        assert!(set_glint_server(&file, Some(entry)).is_err());
        assert!(!dir.join("Claude").join("claude_desktop_config.json.glint-tmp").exists());
        let _ = fs::remove_dir_all(dir);
    }

    /// The AI page, headless: the command line, a button for each one-click client and a
    /// command for each of the others.
    #[test]
    fn ai_page_glint_server() {
        let settings = super::super::config::Settings::default();
        let ctx = egui::Context::default();
        super::super::theme::install_fonts(&ctx);
        super::super::theme::apply(&ctx, &settings);
        let p = Palette::from_settings(&settings);
        let file = |label: &'static str, glint: bool| McpFile { label, path: PathBuf::from(format!("/scratch/{label}.json")), found: true, servers: Some(1), error: None, glint };
        let mut state = AiState { clients: Vec::new(), mcps: vec![file("Claude Code", false), file("Claude Desktop", true), file("Cursor", false), file("Oh My Pi", false), file("Codex", true)], exe: Some(PathBuf::from("/opt/glint/glint")) };
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 900.0))), ..Default::default() };
        let mut text = String::new();
        for _ in 0..2 {
            text.clear();
            let mut out = ctx.run_ui(input.clone(), |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| state.show(ui, &p));
            });
            out.textures_delta.clear();
            for s in &out.shapes {
                if let egui::epaint::Shape::Text(t) = &s.shape {
                    text.push_str(&t.galley.job.text);
                    text.push('\n');
                }
            }
        }
        for want in [
            "Connect an AI client to glint",
            "\"/opt/glint/glint\" env mcp",
            "claude mcp add --scope user glint -- \"/opt/glint/glint\" env mcp",
            // Already there: the command offered is the one that removes it.
            "codex mcp remove glint",
            "Remove",
            "Add",
            "not added",
            "/scratch/Claude Desktop.json",
            "/scratch/Cursor.json",
            "/scratch/Oh My Pi.json",
        ] {
            assert!(text.contains(want), "{want} missing in:\n{text}");
        }
        assert_eq!(state.config_path("Cursor"), Some(PathBuf::from("/scratch/Cursor.json")));
    }
}
