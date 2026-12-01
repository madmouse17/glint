mod ai;
mod api;
pub(crate) mod env;
mod config;
mod files;
mod icons;
mod projects;
mod services;
mod theme;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Frame, Key, Layout, Margin, RichText,
    ScrollArea, Sense, Stroke, TextEdit, Ui, Vec2,
};

use ai::{AiAction, AiState};
use api::ApiState;
use config::{canonical_dir, config_path, home_dir, user_name, Settings, SortKey};
use files::FilesState;
use icons::Icon;
use projects::Projects;
use services::ServiceManager;
use theme::{alpha, Palette};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Dashboard,
    Files,
    Database,
    Terminal,
    Services,
    Ai,
    Api,
    Environment,
    Sites,
    Settings,
}

impl Page {
    const ALL: [Self; 10] = [
        Self::Dashboard,
        Self::Files,
        Self::Database,
        Self::Terminal,
        Self::Services,
        Self::Environment,
        Self::Sites,
        Self::Ai,
        Self::Api,
        Self::Settings,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Dashboard => "Dashboard",
            Self::Files => "Files",
            Self::Database => "Database",
            Self::Terminal => "Terminal",
            Self::Services => "Services",
            Self::Ai => "AI & MCP",
            Self::Api => "API Client",
            Self::Environment => "Environment",
            Self::Sites => "Sites",
            Self::Settings => "Settings",
        }
    }

    fn subtitle(self) -> &'static str {
        match self {
            Self::Dashboard => "Workspace overview and quick actions",
            Self::Files => "Browse and inspect the local filesystem",
            Self::Database => "Launches the external DBX desktop application",
            Self::Terminal => "Open a shell in the current workspace",
            Self::Services => "Service definitions, processes and listening ports",
            Self::Ai => "Coding clients and MCP configuration inventory",
            Self::Api => "Send HTTP requests with curl and inspect responses",
            Self::Environment => "Download and run PHP, Apache and MySQL",
            Self::Sites => "Local *.test sites and their PHP versions",
            Self::Settings => "Appearance, behaviour and integrations",
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::Dashboard => Icon::Dashboard,
            Self::Files => Icon::Folder,
            Self::Database => Icon::Database,
            Self::Terminal => Icon::Terminal,
            Self::Services => Icon::Server,
            Self::Ai => Icon::Cpu,
            Self::Api => Icon::Send,
            Self::Environment => Icon::Server,
            Self::Sites => Icon::Link,
            Self::Settings => Icon::Settings,
        }
    }

    fn group(self) -> &'static str {
        match self {
            Self::Dashboard => "GENERAL",
            Self::Files | Self::Database | Self::Terminal | Self::Services => "WORKSPACE",
            Self::Ai | Self::Api => "TOOLING",
            Self::Environment | Self::Sites => "STACK",
            Self::Settings => "SYSTEM",
        }
    }
}

struct App {
    page: Page,
    settings: Settings,
    applied: Settings,
    palette: Palette,
    files: FilesState,
    toast: Option<(String, f64)>,
    services: ServiceManager,
    projects: Projects,
    ai: AiState,
    api: ApiState,
    env: env::EnvState,
    dbx_launched: bool,
    dbx_error: Option<String>,
}

pub(crate) fn run(start: Option<PathBuf>) -> Result<(), String> {
    let (settings, warning) = Settings::load();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(Vec2::new(1200.0, 800.0))
            .with_min_inner_size(Vec2::new(900.0, 580.0))
            .with_app_id("glint")
            .with_title("glint"),
        ..Default::default()
    };
    eframe::run_native(
        "glint",
        options,
        Box::new(move |cc| Ok(Box::new(App::new(cc, start, settings, warning)))),
    )
    .map_err(|e| e.to_string())
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, start: Option<PathBuf>, settings: Settings, warning: Option<String>) -> Self {
        theme::apply(&cc.egui_ctx, &settings);
        let palette = Palette::new(settings.dark, settings.accent);
        let files = FilesState::new(start, &settings);
        let projects = Projects::new(&settings.start_dir);
        let ai = AiState::scan();
        let (mut services, service_warning) = ServiceManager::load();
        let env = env::EnvState::load(&settings);
        let (_, autostart_error) = services.start_autostart();
        let first_warning = service_warning.or(autostart_error).or(warning);
        Self {
            page: Page::Dashboard,
            applied: settings.clone(),
            settings,
            palette,
            files,
            toast: first_warning.map(|w| (w, 4.0)),
            services,
            projects,
            ai,
            api: ApiState::new(),
            env,
            dbx_launched: false,
            dbx_error: None,
        }
    }

    fn apply_if_changed(&mut self, ctx: &egui::Context) {
        if self.settings != self.applied {
            theme::apply(ctx, &self.settings);
            self.palette = Palette::new(self.settings.dark, self.settings.accent);
            self.applied = self.settings.clone();
        }
    }

    fn notify(&mut self, ctx: &egui::Context, text: impl Into<String>) {
        let now = ctx.input(|i| i.time);
        self.toast = Some((text.into(), now + 3.2));
    }

    fn save(&mut self, ctx: &egui::Context) {
        if self.settings.start_dir.as_os_str().is_empty() || canonical_dir(&self.settings.start_dir).is_none() {
            self.notify(ctx, "Start directory does not exist");
            return;
        }
        self.settings.font_scale = self.settings.font_scale.clamp(0.85, 1.35);
        self.settings.row_height = self.settings.row_height.clamp(24.0, 48.0);
        match self.settings.save() {
            Ok(()) => {
                self.projects.refresh(&self.settings.start_dir);
                self.notify(ctx, "Settings saved");
            }
            Err(e) => self.notify(ctx, e),
        }
    }

    fn open_dbx(&mut self, ctx: &egui::Context) {
        match dbx_gui_path(&self.settings.dbx_path) {
            Some(path) => match launch_dbx(&path) {
                Ok(()) => {
                    self.dbx_error = None;
                    self.notify(ctx, "DBX launched");
                }
                Err(e) => {
                    self.dbx_error = Some(e.clone());
                    self.notify(ctx, e);
                }
            },
            None => {
                let message = String::from("DBX executable not found");
                self.dbx_error = Some(message.clone());
                self.notify(ctx, message);
            }
        }
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        let p = self.palette;
        Frame::new()
            .fill(p.sidebar)
            .inner_margin(Margin { left: 14, right: 14, top: 14, bottom: 12 })
            .show(ui, |ui| {
                ui.set_width(280.0);
                ui.set_height(ui.available_height());
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 3.0);

                ui.horizontal(|ui| {
                    let (logo, _) = ui.allocate_exact_size(Vec2::splat(36.0), Sense::hover());
                    {
                        let painter = ui.painter();
                        painter.rect_filled(logo, CornerRadius::same(10), p.accent);
                        painter.text(
                            logo.center(),
                            Align2::CENTER_CENTER,
                            "G",
                            FontId::proportional(21.0),
                            p.on_accent,
                        );
                    }
                    ui.add_space(2.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new("glint").color(p.text).size(17.5).strong());
                        ui.label(RichText::new("native workspace").color(p.faint).size(10.5));
                    });
                });
                ui.add_space(8.0);
                ui.separator();
                ui.add_space(8.0);

                let mut last_group = "";
                for page in Page::ALL {
                    if page.group() != last_group {
                        last_group = page.group();
                        ui.add_space(if page == Page::Dashboard { 2.0 } else { 10.0 });
                        ui.horizontal(|ui| {
                            ui.add_space(8.0);
                            ui.label(RichText::new(page.group()).color(p.faint).size(9.5).strong());
                        });
                        ui.add_space(2.0);
                    }
                    let active = self.page == page;
                    let (rect, response) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width(), 38.0),
                        Sense::click(),
                    );
                    if active {
                        ui.painter().rect_filled(rect, CornerRadius::same(8), alpha(p.accent, 30));
                        ui.painter().rect_filled(
                            egui::Rect::from_min_size(
                                egui::pos2(rect.left(), rect.top() + 8.0),
                                Vec2::new(3.0, rect.height() - 16.0),
                            ),
                            CornerRadius::same(2),
                            p.accent,
                        );
                    } else if response.hovered() {
                        ui.painter().rect_filled(rect, CornerRadius::same(8), p.hover);
                    }
                    let icon_rect = egui::Rect::from_center_size(
                        egui::pos2(rect.left() + 18.0, rect.center().y),
                        Vec2::splat(16.0),
                    );
                    icons::paint(
                    ui.painter(), icon_rect, page.icon(), if active { p.accent } else { p.muted }, 1.45);
                    ui.painter().text(
                        egui::pos2(rect.left() + 36.0, rect.center().y),
                        Align2::LEFT_CENTER,
                        page.label(),
                        FontId::proportional(13.0),
                        if active { p.text } else { p.muted },
                    );
                    if active {
                        let dot = egui::pos2(rect.right() - 14.0, rect.center().y);
                        ui.painter().circle_filled(dot, 3.0, p.accent);
                    }
                    if response
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        self.page = page;
                    }
                }

                ui.add_space(10.0);
                let footer_h = 104.0;
                let pad = (ui.available_height() - footer_h).max(0.0);
                ui.add_space(pad);
                ui.separator();
                ui.add_space(8.0);
                let label = if self.settings.dark { "Light mode" } else { "Dark mode" };
                let icon = if self.settings.dark { Icon::Sun } else { Icon::Moon };
                let (rect, response) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), 34.0),
                    Sense::click(),
                );
                if response.hovered() {
                    ui.painter().rect_filled(rect, CornerRadius::same(8), p.hover);
                }
                let icon_rect = egui::Rect::from_center_size(
                    egui::pos2(rect.left() + 16.0, rect.center().y),
                    Vec2::splat(15.0),
                );
                icons::paint(
                    ui.painter(), icon_rect, icon, p.muted, 1.4);
                ui.painter().text(
                    egui::pos2(rect.left() + 32.0, rect.center().y),
                    Align2::LEFT_CENTER,
                    label,
                    FontId::proportional(12.0),
                    p.muted,
                );
                if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    self.settings.dark = !self.settings.dark;
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add_space(4.0);
                    ui.label(RichText::new(format!("v{}", env!("CARGO_PKG_VERSION"))).color(p.faint).size(10.0));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(4.0);
                        ui.label(RichText::new("X11 · egui").color(p.faint).size(10.0));
                    });
                });
            });
    }

    fn topbar(&mut self, ui: &mut Ui) {
        let p = self.palette;
        Frame::new()
            .fill(p.bg)
            .inner_margin(Margin { left: 22, right: 18, top: 10, bottom: 10 })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(self.page.label()).color(p.text).size(19.0).strong());
                        ui.label(RichText::new(self.page.subtitle()).color(p.faint).size(11.0));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if topbar_button(ui, Icon::Settings, &p, "Settings").clicked() {
                            self.page = Page::Settings;
                        }
                        ui.add_space(2.0);
                        if topbar_button(
                            ui,
                            if self.settings.dark { Icon::Sun } else { Icon::Moon },
                            &p,
                            "Toggle theme",
                        )
                        .clicked()
                        {
                            self.settings.dark = !self.settings.dark;
                        }
                        ui.add_space(8.0);
                        status_pill(ui, &p);
                    });
                });
            });
        ui.painter().hline(
            ui.max_rect().x_range(),
            ui.cursor().top(),
            Stroke::new(1.0, p.border),
        );
    }

    fn body(&mut self, ui: &mut Ui) {
        let p = self.palette;
        if self.page == Page::Files {
            Frame::new()
                .fill(p.bg)
                .inner_margin(Margin { left: 20, right: 20, top: 16, bottom: 16 })
                .show(ui, |ui| {
                    self.files.show(ui, &mut self.settings, &p);
                });
        } else {
            ScrollArea::vertical()
                .id_salt("glint-page-scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    Frame::new()
                        .fill(p.bg)
                        .inner_margin(Margin { left: 22, right: 22, top: 18, bottom: 22 })
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            match self.page {
                                Page::Dashboard => self.dashboard(ui),
                                Page::Database => self.database(ui),
                                Page::Terminal => self.terminal(ui),
                                Page::Services => self.services_page(ui),
                                Page::Ai => self.ai_page(ui),
                                Page::Api => self.api_page(ui),
                                Page::Environment => self.env.show_environment(ui, &p, &mut self.settings),
                                Page::Sites => self.env.show_sites(ui, &p),
                                Page::Settings => self.settings_page(ui),
                                Page::Files => {}
                            }
                        });
                });
        }
    }

    fn global_keys(&mut self, ctx: &egui::Context) {
        let save = ctx.input(|i| i.modifiers.command && i.key_pressed(Key::S));
        let quit = ctx.input(|i| i.modifiers.command && i.key_pressed(Key::Q));
        if save {
            self.save(ctx);
        }
        if quit {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn toast(&mut self, ui: &Ui) {
        let Some((text, until)) = self.toast.clone() else { return };
        let now = ui.input(|i| i.time);
        if now >= until {
            self.toast = None;
            return;
        }
        let p = self.palette;
        egui::Area::new(egui::Id::new("glint-app-toast"))
            .order(egui::Order::Foreground)
            .anchor(Align2::RIGHT_BOTTOM, Vec2::new(-20.0, -18.0))
            .show(ui.ctx(), |ui| {
                Frame::new()
                    .fill(p.field)
                    .stroke(Stroke::new(1.0, p.border_strong))
                    .corner_radius(9)
                    .inner_margin(Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.label(RichText::new(text).color(p.text).size(12.0));
                    });
            });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.apply_if_changed(&ctx);
        if self.page == Page::Database && !self.dbx_launched {
            self.dbx_launched = true;
            self.open_dbx(&ctx);
        }
        self.services.tick(&ctx, self.page == Page::Services);
        self.env.tick(&ctx);
        self.api.poll(&ctx);
        self.global_keys(&ctx);
        if let Some(path) = self.files.take_open() {
            if let Err(e) = open_path(&path) {
                self.notify(&ctx, e);
            }
        }

        let p = self.palette;
        egui::Panel::left("glint-sidebar")
            .exact_size(280.0)
            .resizable(false)
            .frame(Frame::new().fill(p.sidebar))
            .show(ui, |ui| self.sidebar(ui));
        egui::CentralPanel::default()
            .frame(Frame::new().fill(p.bg).inner_margin(0))
            .show(ui, |ui| {
                egui::Panel::top("glint-topbar")
                    .exact_size(66.0)
                    .frame(Frame::new().fill(p.bg).inner_margin(0))
                    .show(ui, |ui| self.topbar(ui));
                self.body(ui);
            });
        self.toast(ui);
    }
}

fn status_pill(ui: &mut Ui, p: &Palette) {
    let text = if p.dark { "Dark" } else { "Light" };
    let (rect, _) = ui.allocate_exact_size(Vec2::new(60.0, 24.0), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(12), alpha(p.success, 26));
    ui.painter().circle_filled(egui::pos2(rect.left() + 13.0, rect.center().y), 3.2, p.success);
    ui.painter().text(
        egui::pos2(rect.left() + 22.0, rect.center().y),
        Align2::LEFT_CENTER,
        text,
        FontId::proportional(11.0),
        p.success,
    );
}

fn topbar_button(ui: &mut Ui, icon: Icon, p: &Palette, tip: &str) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(8), p.hover);
    }
    icons::paint(
                    ui.painter(),
        egui::Rect::from_center_size(rect.center(), Vec2::splat(16.0)),
        icon,
        if response.hovered() { p.text } else { p.muted },
        1.4,
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip)
}

fn open_path(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = Command::new("cmd");
        c.arg("/C").arg("start").arg("").arg(path);
        c
    };
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = Command::new("open");
        c.arg(path);
        c
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut cmd = {
        let mut c = Command::new("xdg-open");
        c.arg(path);
        c
    };
    use std::process::Stdio;
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("Could not open {}: {e}", path.display()))
}

// __UI_PAGES__

impl App {
    fn dashboard(&mut self, ui: &mut Ui) {
        let p = self.palette;
        Frame::new()
            .fill(p.card)
            .stroke(Stroke::new(1.0, p.border))
            .corner_radius(14)
            .inner_margin(20)
            .show(ui, |ui| {
                ui.set_height(148.0);
                let rect = ui.max_rect();
                let painter = ui.painter();
                for i in 0..3 {
                    let r = 58.0 + i as f32 * 34.0;
                    painter.circle_stroke(
                        egui::pos2(rect.right() - 96.0, rect.center().y),
                        r,
                        Stroke::new(1.0, alpha(p.accent, 46 - i as u8 * 12)),
                    );
                }
                painter.circle_filled(egui::pos2(rect.right() - 96.0, rect.center().y), 30.0, alpha(p.accent, 38));
                icons::paint(
                    painter,
                    egui::Rect::from_center_size(egui::pos2(rect.right() - 96.0, rect.center().y), Vec2::splat(30.0)),
                    Icon::Layers,
                    p.accent,
                    1.7,
                );
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new("Workspace ready").color(p.text).size(22.0).strong());
                        ui.add_space(2.0);
                        ui.label(
                            RichText::new("A native file explorer and local service console, built in Rust.")
                                .color(p.muted)
                                .size(12.0),
                        );
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            if primary_button(ui, "Open files", Icon::Folder, &p).clicked() {
                                self.page = Page::Files;
                            }
                            if ghost_button(ui, "Configure", Icon::Settings, &p).clicked() {
                                self.page = Page::Settings;
                            }
                        });
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(format!("Signed in as {}", user_name()))
                                .color(p.faint)
                                .size(10.5),
                        );
                    });
                    ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
                        ui.add_space(130.0);
                    });
                });
            });

        ui.add_space(12.0);
        let width = (ui.available_width() - 36.0) / 4.0;
        let up = self.services.up_count();
        let managed = self.services.len();
        let folder = self
            .files
            .current
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.files.current.display().to_string());
        let dbx = if dbx_gui_path(&self.settings.dbx_path).is_some() { "Ready" } else { "Missing" };
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            stat_card(ui, width, Icon::File, "Entries", &self.files.items.len().to_string(), "in current folder", &p);
            stat_card(ui, width, Icon::Server, "Services", &format!("{up} / {managed}"), "listening locally", &p);
            stat_card(ui, width, Icon::Database, "DBX", dbx, "external desktop app", &p);
            stat_card(ui, width, Icon::Sun, "Theme", if self.settings.dark { "Dark" } else { "Light" }, &theme::ACCENTS[self.settings.accent.min(theme::ACCENTS.len() - 1)].name, &p);
        });
        ui.add_space(8.0);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            let left = (ui.available_width() - 12.0) * 0.58;
            let right = (ui.available_width() - 12.0) * 0.42;
            ui.allocate_ui_with_layout(Vec2::new(left, 290.0), Layout::top_down(Align::Min), |ui| {
                card(ui, &p, |ui| {
                    ui.set_width(ui.available_width());
                    card_title(ui, "Quick access", "Jump into a workspace folder", &p);
                    ui.add_space(8.0);
                    let entries = [
                        ("Home", Some(home_dir()), Icon::Home),
                        ("Downloads", Some(home_dir().join("Downloads")), Icon::Download),
                        ("Documents", Some(home_dir().join("Documents")), Icon::Documents),
                        ("Desktop", Some(home_dir().join("Desktop")), Icon::Desktop),
                        ("Pictures", Some(home_dir().join("Pictures")), Icon::Pictures),
                        ("Music", Some(home_dir().join("Music")), Icon::Music),
                    ];
                    for (label, path, icon) in entries {
                        let Some(path) = path else { continue };
                        let row = quick_row(ui, label, &path, icon, &p);
                        if row.clicked() {
                            self.files.navigate(&path, &self.settings);
                            self.page = Page::Files;
                        }
                    }
                });
            });
            ui.allocate_ui_with_layout(Vec2::new(right, 290.0), Layout::top_down(Align::Min), |ui| {
                card(ui, &p, |ui| {
                    ui.set_width(ui.available_width());
                    card_title(ui, "Current folder", &folder, &p);
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(self.files.current.display().to_string())
                            .color(p.muted)
                            .size(11.0),
                    );
                    ui.add_space(10.0);
                    ui.separator();
                    ui.add_space(10.0);
                    kv(ui, "Entries", &self.files.items.len().to_string(), &p);
                    let dirs = self.files.items.iter().filter(|i| i.is_dir).count();
                    kv(ui, "Folders", &dirs.to_string(), &p);
                    kv(ui, "Files", &(self.files.items.len().saturating_sub(dirs)).to_string(), &p);
                    ui.add_space(8.0);
                    if ghost_button(ui, "Browse folder", Icon::External, &p).clicked() {
                        let current = self.files.current.clone();
                        self.files.navigate(&current, &self.settings);
                        self.page = Page::Files;
                    }
                });
            });
        });
        ui.add_space(12.0);
        let mut open_project: Option<PathBuf> = None;
        card(ui, &p, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    card_title(
                        ui,
                        "Projects",
                        &format!(
                            "{} detected under {}",
                            self.projects.items.len(),
                            self.projects.root.display()
                        ),
                        &p,
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ghost_button(ui, "Refresh", Icon::Refresh, &p).clicked() {
                        self.projects.refresh(&self.settings.start_dir);
                    }
                });
            });
            ui.add_space(8.0);
            if self.projects.items.is_empty() {
                empty_hint(
                    ui,
                    Icon::Layers,
                    "No projects detected",
                    "A folder counts as a project when it contains a known marker such as Cargo.toml, package.json or .git.",
                    &p,
                );
            } else {
                for project in self.projects.items.iter().take(6) {
                    if quick_row(ui, &project.title(), &project.path, Icon::Code, &p).clicked() {
                        open_project = Some(project.path.clone());
                    }
                }
                if self.projects.items.len() > 6 {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!(
                            "{} more not shown",
                            self.projects.items.len() - 6
                        ))
                        .color(p.faint)
                        .size(10.0),
                    );
                }
            }
        });
        if let Some(path) = open_project {
            self.files.navigate(&path, &self.settings);
            self.page = Page::Files;
        }
        ui.add_space(12.0);
        card(ui, &p, |ui| {
            ui.set_width(ui.available_width());
            card_title(ui, "System", "Runtime and configuration", &p);
            ui.add_space(10.0);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 26.0;
                kv(ui, "User", &user_name(), &p);
                kv(ui, "Host", &host_name(), &p);
                kv(ui, "Platform", std::env::consts::OS, &p);
                kv(ui, "Config", &config_path().display().to_string(), &p);
            });
        });
    }

    fn services_page(&mut self, ui: &mut Ui) {
        let p = self.palette;
        self.services.show(ui, &p);
    }

    fn ai_page(&mut self, ui: &mut Ui) {
        let p = self.palette;
        match self.ai.show(ui, &p) {
            Some(AiAction::Refresh) => self.ai = AiState::scan(),
            Some(AiAction::Open(path)) => {
                if let Err(e) = open_path(&path) {
                    self.notify(ui.ctx(), e);
                }
            }
            None => {}
        }
    }

    fn api_page(&mut self, ui: &mut Ui) {
        let p = self.palette;
        self.api.show(ui, &p);
    }

    fn database(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let path = dbx_gui_path(&self.settings.dbx_path);
        card(ui, &p, |ui| {
            ui.set_width(ui.available_width());
            card_title(ui, "DBX desktop", "Schema browsing and queries open in the external DBX application", &p);
            ui.add_space(14.0);
            egui::Grid::new("dbx-launcher-grid")
                .num_columns(2)
                .spacing([22.0, 12.0])
                .show(ui, |ui| {
                    setting_label(ui, "Executable", "Configured path, then /usr/bin/dbx, then GLINT_DBX", &p);
                    match &path {
                        Some(path) => {
                            ui.label(
                                RichText::new(path.display().to_string())
                                    .font(FontId::monospace(11.5))
                                    .color(p.text),
                            );
                        }
                        None => {
                            ui.label(RichText::new("Not found").color(p.danger).size(11.5));
                        }
                    }
                    ui.end_row();

                    setting_label(ui, "Handoff", "This page launches DBX; glint never proxies SQL", &p);
                    ui.label(
                        RichText::new(if self.dbx_launched { "Launch requested" } else { "Not launched yet" })
                            .color(if self.dbx_launched { p.success } else { p.faint })
                            .size(11.0),
                    );
                    ui.end_row();
                });
            if let Some(error) = &self.dbx_error {
                ui.add_space(8.0);
                ui.label(RichText::new(error).color(p.danger).size(11.0));
            }
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                if primary_button(ui, "Open DBX", Icon::Database, &p).clicked() {
                    self.open_dbx(ui.ctx());
                }
                if ghost_button(ui, "Set executable", Icon::Settings, &p).clicked() {
                    self.page = Page::Settings;
                }
            });
            ui.add_space(10.0);
            ui.label(
                RichText::new("DBX starts detached; closing glint leaves it running. The executable path is stored in config.conf.")
                    .color(p.faint)
                    .size(10.5),
            );
        });
    }

    fn terminal(&mut self, ui: &mut Ui) {
        let p = self.palette;
        card(ui, &p, |ui| {
            ui.set_width(ui.available_width());
            card_title(ui, "Terminal", "Open a shell in the current folder", &p);
            ui.add_space(10.0);
            Frame::new()
                .fill(p.field)
                .stroke(Stroke::new(1.0, p.border))
                .corner_radius(8)
                .inner_margin(10)
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(self.files.current.display().to_string())
                            .font(FontId::monospace(11.5))
                            .color(p.text),
                    );
                });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if primary_button(ui, "Open terminal", Icon::Terminal, &p).clicked() {
                    let cwd = self.files.current.clone();
                    match spawn_terminal(&cwd) {
                        Ok(()) => self.notify(ui.ctx(), "Terminal launched"),
                        Err(e) => self.notify(ui.ctx(), e),
                    }
                }
                if ghost_button(ui, "Copy path", Icon::Copy, &p).clicked() {
                    ui.ctx().copy_text(self.files.current.display().to_string());
                    self.notify(ui.ctx(), "Path copied");
                }
            });
            ui.add_space(14.0);
            ui.label(RichText::new("Suggested commands").color(p.muted).size(11.5));
            ui.add_space(6.0);
            for cmd in ["glint -lah", "glint -lR .", "dbx doctor"] {
                Frame::new()
                    .fill(p.field)
                    .corner_radius(7)
                    .inner_margin(Margin::symmetric(9, 6))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(cmd).font(FontId::monospace(11.5)).color(p.text));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ghost_button(ui, "Copy", Icon::Copy, &p).clicked() {
                                    ui.ctx().copy_text(cmd.to_string());
                                }
                            });
                        });
                    });
                ui.add_space(4.0);
            }
        });
        ui.add_space(12.0);
        card(ui, &p, |ui| {
            ui.set_width(ui.available_width());
            card_title(ui, "Shortcuts", "Global window bindings", &p);
            ui.add_space(8.0);
            kv(ui, "Ctrl + S", "Save settings", &p);
            kv(ui, "Ctrl + Q", "Close glint", &p);
            kv(ui, "F5", "Refresh file listing", &p);
            kv(ui, "Backspace", "Parent folder", &p);
            kv(ui, "Alt + Left / Right", "History navigation", &p);
        });
    }

    fn settings_page(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let changed = self.settings != self.applied;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Preferences").color(p.text).size(17.0).strong());
            if changed {
                ui.add_space(8.0);
                let (rect, _) = ui.allocate_exact_size(Vec2::new(92.0, 20.0), Sense::hover());
                ui.painter().rect_filled(rect, CornerRadius::same(10), alpha(p.warning, 28));
                ui.painter().text(rect.center(), Align2::CENTER_CENTER, "Unsaved", FontId::proportional(10.0), p.warning);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if primary_button(ui, "Save changes", Icon::Check, &p).clicked() {
                    self.save(ui.ctx());
                }
                ui.add_space(6.0);
                if ghost_button(ui, "Reset", Icon::Refresh, &p).clicked() {
                    self.settings = Settings::default();
                    self.files.refresh(&self.settings);
                }
            });
        });
        ui.add_space(10.0);

        card(ui, &p, |ui| {
            ui.set_width(ui.available_width());
            card_title(ui, "Appearance", "Theme, accent and density", &p);
            ui.add_space(10.0);
            egui::Grid::new("appearance-grid")
                .num_columns(2)
                .spacing([22.0, 14.0])
                .show(ui, |ui| {
                    setting_label(ui, "Theme", "Dark or light palette", &p);
                    ui.horizontal(|ui| {
                        for (dark, label, icon) in [(true, "Dark", Icon::Moon), (false, "Light", Icon::Sun)] {
                            if segment(ui, label, icon, self.settings.dark == dark, &p).clicked() {
                                self.settings.dark = dark;
                            }
                        }
                    });
                    ui.end_row();

                    setting_label(ui, "Accent", "Selection and highlight colour", &p);
                    ui.horizontal(|ui| {
                        for (idx, accent) in theme::ACCENTS.iter().enumerate() {
                            let selected = self.settings.accent == idx;
                            let (rect, response) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::click());
                            if selected {
                                ui.painter().circle_stroke(rect.center(), 11.0, Stroke::new(2.0, accent.color));
                            }
                            ui.painter().circle_filled(rect.center(), 7.0, accent.color);
                            if response.clicked() {
                                self.settings.accent = idx;
                            }
                            response.on_hover_text(accent.name).on_hover_cursor(egui::CursorIcon::PointingHand);
                        }
                    });
                    ui.end_row();

                    setting_label(ui, "Font scale", "Interface text size", &p);
                    ui.add(
                        egui::Slider::new(&mut self.settings.font_scale, 0.85..=1.35)
                            .step_by(0.05)
                            .fixed_decimals(2)
                            .show_value(true),
                    );
                    ui.end_row();

                    setting_label(ui, "Row height", "File list density", &p);
                    ui.add(
                        egui::Slider::new(&mut self.settings.row_height, 24.0..=48.0)
                            .step_by(2.0)
                            .suffix(" px"),
                    );
                    ui.end_row();
                });
        });
        ui.add_space(12.0);

        card(ui, &p, |ui| {
            ui.set_width(ui.available_width());
            card_title(ui, "Files", "Start location and listing defaults", &p);
            ui.add_space(10.0);
            egui::Grid::new("files-grid")
                .num_columns(2)
                .spacing([22.0, 14.0])
                .show(ui, |ui| {
                    setting_label(ui, "Start directory", "Validated on save", &p);
                    ui.vertical(|ui| {
                        let mut text = self.settings.start_dir.display().to_string();
                        let edit = ui.add(
                            TextEdit::singleline(&mut text)
                                .desired_width(340.0)
                                .font(FontId::monospace(11.5))
                                .hint_text("/home/user"),
                        );
                        if edit.changed() {
                            self.settings.start_dir = PathBuf::from(text);
                        }
                        if canonical_dir(&self.settings.start_dir).is_none() {
                            ui.label(RichText::new("Directory does not exist").color(p.warning).size(10.0));
                        }
                    });
                    ui.end_row();

                    setting_label(ui, "Defaults", "Applied to new listings", &p);
                    ui.vertical(|ui| {
                        ui.checkbox(&mut self.settings.show_hidden, "Show hidden files");
                        ui.checkbox(&mut self.settings.human, "Human-readable sizes");
                        ui.checkbox(&mut self.settings.dirs_first, "Folders first");
                    });
                    ui.end_row();

                    setting_label(ui, "Sorting", "Default order", &p);
                    ui.horizontal(|ui| {
                        egui::ComboBox::from_id_salt("sort-key")
                            .selected_text(self.settings.sort.label())
                            .width(130.0)
                            .show_ui(ui, |ui| {
                                for key in SortKey::ALL {
                                    ui.selectable_value(&mut self.settings.sort, key, key.label());
                                }
                            });
                        if segment(ui, "Ascending", Icon::SortAsc, self.settings.ascending, &p).clicked() {
                            self.settings.ascending = true;
                        }
                        if segment(ui, "Descending", Icon::SortDesc, !self.settings.ascending, &p).clicked() {
                            self.settings.ascending = false;
                        }
                    });
                    ui.end_row();
                });
        });
        ui.add_space(12.0);

        card(ui, &p, |ui| {
            ui.set_width(ui.available_width());
            card_title(ui, "DBX executable", "Desktop application launched by the Database page", &p);
            ui.add_space(10.0);
            egui::Grid::new("dbx-grid")
                .num_columns(2)
                .spacing([22.0, 14.0])
                .show(ui, |ui| {
                    setting_label(ui, "Path", "Empty means /usr/bin/dbx, /usr/local/bin/dbx, then GLINT_DBX", &p);
                    ui.vertical(|ui| {
                        let mut path = self.settings.dbx_path.clone();
                        let edit = ui.add(
                            TextEdit::singleline(&mut path)
                                .desired_width(340.0)
                                .font(FontId::monospace(11.5))
                                .hint_text("/usr/bin/dbx"),
                        );
                        if edit.changed() {
                            self.settings.dbx_path = path;
                        }
                        ui.label(
                            RichText::new(match dbx_gui_path(&self.settings.dbx_path) {
                                Some(b) => format!("Resolved: {}", b.display()),
                                None => String::from("No DBX executable resolved"),
                            })
                            .color(p.faint)
                            .size(10.0),
                        );
                    });
                    ui.end_row();
                });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ghost_button(ui, "Launch now", Icon::Database, &p).clicked() {
                    self.open_dbx(ui.ctx());
                }
                if ghost_button(ui, "Open config folder", Icon::Folder, &p).clicked() {
                    let parent = config_path().parent().map(Path::to_path_buf);
                    if let Some(parent) = parent {
                        if let Err(e) = open_path(&parent) {
                            self.notify(ui.ctx(), e);
                        }
                    }
                }
            });
            ui.add_space(8.0);
            ui.label(
                RichText::new(format!("Config file: {}", config_path().display()))
                    .color(p.faint)
                    .size(10.0),
            );
        });
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            if primary_button(ui, "Save changes", Icon::Check, &p).clicked() {
                self.save(ui.ctx());
            }
            if ghost_button(ui, "Revert", Icon::Close, &p).clicked() {
                self.settings = self.applied.clone();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new("Ctrl + S to save").color(p.faint).size(10.5));
            });
        });
    }
}

// __UI_HELPERS__

fn card<R>(ui: &mut Ui, p: &Palette, add: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(12)
        .inner_margin(16)
        .show(ui, add)
        .inner
}

fn card_title(ui: &mut Ui, title: &str, subtitle: &str, p: &Palette) {
    ui.label(RichText::new(title).color(p.text).size(14.5).strong());
    ui.label(RichText::new(subtitle).color(p.faint).size(10.5));
}

fn setting_label(ui: &mut Ui, title: &str, subtitle: &str, p: &Palette) {
    ui.vertical(|ui| {
        ui.label(RichText::new(title).color(p.text).size(12.0));
        ui.label(RichText::new(subtitle).color(p.faint).size(10.0));
    });
}

fn action_button(ui: &mut Ui, label: &str, icon: Icon, primary: bool, p: &Palette, enabled: bool) -> egui::Response {
    let font = FontId::proportional(12.0);
    let galley = ui.painter().layout_no_wrap(label.to_string(), font.clone(), p.text);
    let width = galley.size().x + 42.0;
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 30.0), sense);
    let hovered = enabled && response.hovered();
    let fill = if primary {
        if hovered { p.accent } else { p.accent }
    } else if hovered {
        p.hover
    } else {
        Color32::TRANSPARENT
    };
    let stroke = if primary {
        Stroke::NONE
    } else {
        Stroke::new(1.0, if hovered { p.border_strong } else { p.border })
    };
    ui.painter().rect(rect, CornerRadius::same(7), fill, stroke, egui::StrokeKind::Inside);
    let fg = if !enabled {
        p.faint
    } else if primary {
        p.on_accent
    } else {
        p.text
    };
    let icon_rect = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 15.0, rect.center().y),
        Vec2::splat(14.0),
    );
    icons::paint(ui.painter(), icon_rect, icon, fg, 1.4);
    ui.painter().text(
        egui::pos2(rect.left() + 27.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        font,
        fg,
    );
    if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    }
}

fn primary_button(ui: &mut Ui, label: &str, icon: Icon, p: &Palette) -> egui::Response {
    action_button(ui, label, icon, true, p, true)
}

fn ghost_button(ui: &mut Ui, label: &str, icon: Icon, p: &Palette) -> egui::Response {
    action_button(ui, label, icon, false, p, true)
}

fn segment(ui: &mut Ui, label: &str, icon: Icon, selected: bool, p: &Palette) -> egui::Response {
    let font = FontId::proportional(11.5);
    let galley = ui.painter().layout_no_wrap(label.to_string(), font.clone(), p.text);
    let width = galley.size().x + 40.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 28.0), Sense::click());
    let fill = if selected {
        alpha(p.accent, 32)
    } else if response.hovered() {
        p.hover
    } else {
        p.field
    };
    let stroke = if selected {
        Stroke::new(1.0, alpha(p.accent, 120))
    } else {
        Stroke::new(1.0, p.border)
    };
    ui.painter().rect(rect, CornerRadius::same(6), fill, stroke, egui::StrokeKind::Inside);
    let fg = if selected { p.accent } else { p.muted };
    icons::paint(
        ui.painter(),
        egui::Rect::from_center_size(egui::pos2(rect.left() + 14.0, rect.center().y), Vec2::splat(13.0)),
        icon,
        fg,
        1.3,
    );
    ui.painter().text(
        egui::pos2(rect.left() + 25.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        font,
        fg,
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn stat_card(ui: &mut Ui, width: f32, icon: Icon, label: &str, value: &str, hint: &str, p: &Palette) {
    Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(12)
        .inner_margin(14)
        .show(ui, |ui| {
            ui.set_width(width - 28.0);
            ui.set_height(84.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(label).color(p.faint).size(10.5).strong());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::hover());
                    ui.painter().rect_filled(r, CornerRadius::same(6), alpha(p.accent, 24));
                    icons::paint(ui.painter(), r.shrink(5.0), icon, p.accent, 1.4);
                });
            });
            ui.add_space(4.0);
            ui.label(RichText::new(value).color(p.text).size(20.0).strong());
            ui.label(RichText::new(hint).color(p.faint).size(10.0));
        });
}

fn quick_row(ui: &mut Ui, label: &str, path: &Path, icon: Icon, p: &Palette) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 32.0), Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(6), p.hover);
    }
    icons::paint(
        ui.painter(),
        egui::Rect::from_center_size(egui::pos2(rect.left() + 15.0, rect.center().y), Vec2::splat(15.0)),
        icon,
        p.accent,
        1.4,
    );
    ui.painter().text(
        egui::pos2(rect.left() + 28.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(12.0),
        p.text,
    );
    let name = path.display().to_string();
    let clipped = ui.painter().layout(
        name,
        FontId::proportional(10.0),
        p.faint,
        (rect.width() - 120.0).max(20.0),
    );
    ui.painter().galley(
        egui::pos2(rect.right() - clipped.size().x - 22.0, rect.center().y - clipped.size().y / 2.0),
        clipped,
        p.faint,
    );
    icons::paint(
        ui.painter(),
        egui::Rect::from_center_size(egui::pos2(rect.right() - 12.0, rect.center().y), Vec2::splat(12.0)),
        Icon::ChevronRight,
        p.faint,
        1.2,
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn kv(ui: &mut Ui, label: &str, value: &str, p: &Palette) {
    ui.vertical(|ui| {
        ui.label(RichText::new(label).color(p.faint).size(10.0));
        ui.add(egui::Label::new(RichText::new(value).color(p.text).size(11.5)).truncate());
    });
}

fn empty_hint(ui: &mut Ui, icon: Icon, title: &str, text: &str, p: &Palette) {
    Frame::new()
        .fill(p.field)
        .corner_radius(9)
        .inner_margin(18)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.vertical_centered(|ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::hover());
                icons::paint(ui.painter(), r.shrink(4.0), icon, p.faint, 1.5);
                ui.add_space(4.0);
                ui.label(RichText::new(title).color(p.muted).size(12.0));
                ui.label(RichText::new(text).color(p.faint).size(10.5));
            });
        });
}

fn host_name() -> String {
    std::env::var("HOSTNAME")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok().map(|s| s.trim().to_string()))
        .or_else(|| std::env::var("COMPUTERNAME").ok())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| String::from("localhost"))
}

fn dbx_gui_path(configured: &str) -> Option<PathBuf> {
    if !configured.trim().is_empty() {
        let path = PathBuf::from(configured.trim());
        return path.is_file().then_some(path);
    }
    for candidate in ["/usr/bin/dbx", "/usr/local/bin/dbx"] {
        let path = Path::new(candidate);
        if path.is_file() {
            return Some(path.to_path_buf());
        }
    }
    if let Some(path) = std::env::var_os("GLINT_DBX").map(PathBuf::from) {
        if path.is_file() {
            return Some(path);
        }
    }
    ai::which("dbx")
}

fn launch_dbx(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        let mut child = Command::new("sh")
            .arg("-c")
            .arg("exec \"$1\" >/dev/null 2>&1 &")
            .arg("glint-dbx")
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Could not launch DBX: {e}"))?;
        child.wait().map_err(|e| format!("Could not launch DBX: {e}"))?;
    }
    #[cfg(not(unix))]
    {
        Command::new(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Could not launch DBX: {e}"))?;
    }
    Ok(())
}

fn spawn_terminal(cwd: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        Command::new("cmd")
            .arg("/C")
            .arg("start")
            .arg("cmd")
            .arg("/K")
            .arg("cd")
            .arg("/d")
            .arg(cwd)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Could not launch terminal: {e}"))
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg("-a")
            .arg("Terminal")
            .arg(cwd)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Could not launch Terminal: {e}"))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let mut last = String::from("no terminal emulator found");
        for term in ["x-terminal-emulator", "xfce4-terminal", "gnome-terminal", "konsole", "xterm"] {
            match Command::new(term).current_dir(cwd).spawn() {
                Ok(_) => return Ok(()),
                Err(e) => last = format!("{term}: {e}"),
            }
        }
        Err(format!("Could not launch terminal ({last})"))
    }
}
