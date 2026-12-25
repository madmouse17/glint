mod ai;
mod backdrop;
pub(crate) mod env;
mod config;
pub(crate) mod crash;
mod embed;
mod hurlpage;
mod icons;
mod install;
mod login;
mod projects;
mod services;
mod theme;
mod tray;
mod update;
mod usage;

use std::path::{Path, PathBuf};
use std::process::Command;

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Frame, Key, Layout, Margin, RichText,
    ScrollArea, Sense, Stroke, TextEdit, Ui, Vec2,
};

use ai::{AiAction, AiState};
use config::{canonical_dir, config_path, user_name, Settings};
use env::platform::{Pick, PickJob};
use icons::Icon;
use projects::Projects;
use services::ServiceManager;
use theme::{Glass, Palette};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Dashboard,
    Database,
    Terminal,
    Services,
    Ai,
    Api,
    Environment,
    Ports,
    Sites,
    Logs,
    Mail,
    Settings,
    Doctor,
}

impl Page {
    const ALL: [Self; 13] = [
        Self::Dashboard,
        Self::Database,
        Self::Terminal,
        Self::Services,
        Self::Environment,
        Self::Ports,
        Self::Sites,
        Self::Logs,
        Self::Mail,
        Self::Ai,
        Self::Api,
        Self::Settings,
        Self::Doctor,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Dashboard => "Dashboard",
            Self::Database => "Database",
            Self::Terminal => "Terminal",
            Self::Services => "Services",
            Self::Ai => "AI & MCP",
            Self::Api => "API Client",
            Self::Environment => "Environment",
            Self::Ports => "Ports",
            Self::Sites => "Sites",
            Self::Logs => "Logs",
            Self::Mail => "Mail",
            Self::Settings => "Settings",
            Self::Doctor => "Doctor",
        }
    }

    fn subtitle(self) -> &'static str {
        match self {
            Self::Dashboard => "Stack status, sites and quick actions",
            Self::Database => "The DBX desktop application, hosted inside glint where the OS allows",
            Self::Terminal => "Open a shell in the current workspace",
            Self::Services => "Service definitions, processes and listening ports",
            Self::Ai => "Coding clients and MCP configuration inventory",
            Self::Api => "Run .hurl request files with Hurl",
            Self::Environment => "Download and run PHP, Apache and MySQL",
            Self::Ports => "The ports glint's services listen on, and who else holds them",
            Self::Sites => "Local *.test sites and their PHP versions",
            Self::Logs => "Laravel and CodeIgniter logs of every site, plus glint's own",
            Self::Mail => "Mailpit's inbox: the mail your sites send",
            Self::Settings => "Appearance, behaviour and integrations",
            Self::Doctor => "Ports, runtime, hosts, PATH and processes checked in one place",
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::Dashboard => Icon::Dashboard,
            Self::Database => Icon::Database,
            Self::Terminal => Icon::Terminal,
            Self::Services => Icon::Server,
            Self::Ai => Icon::Cpu,
            // No two pages share an icon: the collapsed sidebar shows nothing else.
            Self::Api => Icon::Code,
            Self::Environment => Icon::Layers,
            Self::Ports => Icon::Globe,
            Self::Sites => Icon::Link,
            Self::Logs => Icon::FileText,
            Self::Mail => Icon::Send,
            Self::Settings => Icon::Settings,
            Self::Doctor => Icon::Wrench,
        }
    }

    fn group(self) -> &'static str {
        match self {
            Self::Dashboard => "GENERAL",
            Self::Database | Self::Terminal | Self::Services => "WORKSPACE",
            Self::Ai | Self::Api => "TOOLING",
            Self::Environment | Self::Ports | Self::Sites | Self::Logs | Self::Mail => "STACK",
            Self::Settings | Self::Doctor => "SYSTEM",
        }
    }
}

struct App {
    page: Page,
    settings: Settings,
    applied: Settings,
    palette: Palette,
    toast: Option<(String, f64)>,
    services: ServiceManager,
    projects: Projects,
    ai: AiState,
    env: env::EnvState,
    hurl: hurlpage::HurlPage,
    dbx_launched: bool,
    dbx_error: Option<String>,
    dbx: embed::Dbx,
    /// The Database page's DBX area this frame (points); `None` on other pages.
    dbx_slot: Option<egui::Rect>,
    backdrop: backdrop::Backdrop,
    updater: update::Updater,
    /// Settings has edits that are not on disk: the save bar shows.
    settings_dirty: bool,
    /// A section tab (or the sidebar's Update button) was clicked: its card scrolls into view once.
    settings_jump: Option<usize>,
    meter: usage::Meter,
    icon: egui::IconData,
    tray: tray::Tray,
    /// `settings.tray` as last applied to the icon, and why the icon could not be shown.
    tray_on: bool,
    tray_note: Option<String>,
    /// The OS login entry exists (read back from the OS, not config).
    login_on: bool,
    /// This glint is the installed copy (Settings offers Uninstall); the Uninstall click waits for Confirm.
    installed: Option<install::Layout>,
    uninstall_confirm: bool,
    /// Quit from the tray or Ctrl+Q: the close is not turned into hiding.
    quitting: bool,
    /// The first close to the tray waits for its toast before hiding (window time).
    hide_at: Option<f64>,
    /// Launched at login: hide (tray) or minimize after the first frame.
    start_cmd: Option<egui::ViewportCommand>,
    /// The window was checked against the screen size once.
    fitted: bool,
    /// Settings' Browse dialogs: start directory, DBX executable.
    start_pick: PickJob,
    dbx_pick: PickJob,
}

/// `login`: started by the OS login entry (`--tray`).
pub(crate) fn run(start: Option<PathBuf>, login: bool) -> Result<(), String> {
    let (mut settings, warning) = Settings::load();
    apply_start_dir(&mut settings, start.as_deref())?;
    // Started from an unzipped download: the setup window installs or updates glint first.
    if !login {
        if let Some(layout) = install::offer() {
            return install::run(layout, &settings);
        }
    }
    // Another glint manages this data root: bring its window back (it may be hidden in the tray).
    if env::ask_to_show(&env::EnvPaths::new(&settings.env_root).root) {
        return Ok(());
    }
    let options = native_options(
        egui::ViewportBuilder::default()
            .with_inner_size(Vec2::new(1200.0, 800.0))
            .with_min_inner_size(Vec2::new(900.0, 580.0))
            .with_app_id("glint")
            .with_title("glint")
            .with_drag_and_drop(true)
            .with_icon(std::sync::Arc::new(window_icon())),
    );
    eframe::run_native(
        "glint",
        options,
        Box::new(move |cc| Ok(Box::new(App::new(cc, settings, warning, login)))),
    )
    .map_err(|e| e.to_string())
}

/// eframe's options for a glint window. On Linux an X display wins when there is one (also
/// XWayland): there the tray can hide the window and DBX can be hosted. Without one glint is
/// a Wayland client.
pub(crate) fn native_options(viewport: egui::ViewportBuilder) -> eframe::NativeOptions {
    #[allow(unused_mut)]
    let mut options = eframe::NativeOptions { viewport, ..Default::default() };
    #[cfg(target_os = "linux")]
    if x_display() {
        options.event_loop_builder = Some(Box::new(|builder| {
            use winit::platform::x11::EventLoopBuilderExtX11 as _;
            builder.with_x11();
        }));
    }
    options
}

/// Is there an X11 display to open? On Linux, glint without one runs on Wayland.
fn x_display() -> bool {
    std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty())
}

/// Takes the window off the screen while glint stays in the tray. Wayland has no hidden
/// windows, so there it is minimized.
fn hide_cmd() -> egui::ViewportCommand {
    if cfg!(target_os = "linux") && !x_display() {
        egui::ViewportCommand::Minimized(true)
    } else {
        egui::ViewportCommand::Visible(false)
    }
}

fn apply_start_dir(settings: &mut Settings, start: Option<&Path>) -> Result<(), String> {
    if let Some(start) = start {
        // Not `canonicalize`: on Windows that gives a `\\?\` path, which cmd cannot start in.
        let dir = std::path::absolute(start)
            .ok()
            .filter(|dir| dir.is_dir())
            .ok_or_else(|| format!("start directory is not an accessible directory: {}", start.display()))?;
        settings.start_dir = dir;
    }
    Ok(())
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, mut settings: Settings, warning: Option<String>, login: bool) -> Self {
        theme::install_fonts(&cc.egui_ctx);
        theme::apply(&cc.egui_ctx, &settings);
        let palette = Palette::from_settings(&settings);
        let projects = Projects::new(&settings.start_dir);
        let ai = AiState::scan();
        let (mut services, service_warning) = ServiceManager::load();
        let env = env::EnvState::load(&settings);
        let (_, autostart_error) = services.start_autostart();
        // Remember the crash log as seen; not when the config could not be read (saving would
        // replace it with defaults).
        let crashed = crash::unseen(&crash::log_path(&settings), &settings.crash_seen).map(|(text, stamp)| {
            if warning.is_none() {
                let (mut disk, _) = Settings::load();
                disk.crash_seen = stamp.clone();
                let _ = disk.save();
                settings.crash_seen = stamp;
            }
            text
        });
        let first_warning = service_warning.or(autostart_error).or(warning);
        update::cleanup_old();
        let mut updater = update::Updater::new(env!("CARGO_PKG_VERSION"), settings.update.clone());
        updater.on_launch();
        let ctx = cc.egui_ctx.clone();
        embed::set_waker(move || ctx.request_repaint());
        // A DBX left running by a glint that was killed: show it again instead of starting another.
        let mut dbx = embed::Dbx::new(env.paths.root.join("run").join("dbx.state"));
        let recovered = dbx.recover();
        let icon = window_icon();
        let mut tray = tray::Tray::new(&cc.egui_ctx);
        let tray_note = if settings.tray { tray.set(true, &icon).err() } else { None };
        let login_on = std::env::current_exe().is_ok_and(|exe| login::Login::system().refresh(&exe));
        let start_cmd = login.then(|| {
            if tray.shown() {
                hide_cmd()
            } else {
                egui::ViewportCommand::Minimized(true)
            }
        });
        Self {
            tray_on: settings.tray,
            page: Page::Dashboard,
            applied: settings.clone(),
            settings,
            palette,
            toast: match (first_warning.or(recovered.map(String::from)), crashed) {
                (Some(w), Some(c)) => Some((format!("{w}\n{c}"), 12.0)),
                (None, Some(c)) => Some((c, 12.0)),
                (w, None) => w.map(|w| (w, 4.0)),
            },
            services,
            projects,
            ai,
            env,
            hurl: hurlpage::HurlPage::new(),
            dbx_launched: recovered.is_some(),
            dbx_error: None,
            dbx,
            dbx_slot: None,
            backdrop: backdrop::Backdrop::default(),
            updater,
            settings_dirty: false,
            settings_jump: None,
            meter: usage::Meter::default(),
            icon,
            tray,
            tray_note,
            login_on,
            installed: install::Layout::system().filter(install::Layout::is_current),
            uninstall_confirm: false,
            quitting: false,
            hide_at: None,
            start_cmd,
            fitted: false,
            start_pick: Default::default(),
            dbx_pick: Default::default(),
        }
    }

    /// Tray actions, the close-to-tray rule and show requests from a second `glint --ui`.
    fn tray_tick(&mut self, ctx: &egui::Context) {
        if let Some(cmd) = self.start_cmd.take() {
            ctx.send_viewport_cmd(cmd);
            // Started hidden at login: left as it is.
            self.fitted = true;
        }
        if !self.fitted {
            if let Some(monitor) = ctx.input(|i| i.viewport().monitor_size) {
                self.fitted = true;
                // A screen smaller than the 1200x800 window, its title bar and a taskbar
                // (1024x768, 1366x768): fill it. Windows left the window hanging off the edge.
                if monitor.x < 1216.0 || monitor.y < 880.0 {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
                }
            }
        }
        if self.settings.tray != self.tray_on {
            self.tray_on = self.settings.tray;
            self.tray_note = self.tray.set(self.tray_on, &self.icon).err();
        }
        if self.tray.shown() {
            self.tray.set_status(&match self.env.running_count() {
                0 => String::from("No services running"),
                1 => String::from("1 service running"),
                n => format!("{n} services running"),
            });
        }
        while let Some(action) = self.tray.poll() {
            match action {
                tray::Action::Open => self.show_window(ctx),
                tray::Action::Start => {
                    if let Err(e) = self.env.start_stack() {
                        self.notify(ctx, e);
                    }
                }
                tray::Action::Stop => self.env.stop_stack(),
                tray::Action::Quit => self.quit(ctx),
            }
        }
        if !self.quitting && self.env.take_show_request() {
            self.show_window(ctx);
        }
        let now = ctx.input(|i| i.time);
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting && self.tray.shown() && self.settings.tray_close {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if self.settings.tray_hint_seen {
                ctx.send_viewport_cmd(hide_cmd());
            } else {
                self.notify(ctx, "glint is still running in the tray. Turn this off in Settings.");
                self.hide_at = Some(now + 3.0);
                self.settings.tray_hint_seen = true;
                self.applied.tray_hint_seen = true;
                // Not over a config.conf that could not be read: saving would replace it with defaults.
                if let (mut disk, None) = Settings::load() {
                    disk.tray_hint_seen = true;
                    let _ = disk.save();
                }
            }
        }
        if let Some(at) = self.hide_at {
            if now >= at {
                self.hide_at = None;
                ctx.send_viewport_cmd(hide_cmd());
            } else {
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(at - now));
            }
        }
    }

    fn show_window(&mut self, ctx: &egui::Context) {
        self.hide_at = None;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        if ctx.input(|i| i.viewport().minimized) == Some(true) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    /// Really exits (tray Quit, Ctrl+Q): services stop as when closing without a tray.
    fn quit(&mut self, ctx: &egui::Context) {
        self.quitting = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        ctx.request_repaint();
    }

    fn set_login(&mut self, ctx: &egui::Context, on: bool) {
        let entry = login::Login::system();
        let result = std::env::current_exe().map_err(|e| e.to_string()).and_then(|exe| entry.set(on, &exe));
        if let Err(e) = result {
            self.notify(ctx, e);
        }
        self.login_on = entry.enabled();
    }

    fn apply_if_changed(&mut self, ctx: &egui::Context) {
        if self.settings != self.applied {
            theme::apply(ctx, &self.settings);
            self.palette = Palette::from_settings(&self.settings);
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
        self.settings.update = self.updater.settings().clone();
        match self.settings.save() {
            Ok(()) => {
                self.settings_dirty = false;
                self.projects.refresh(&self.settings.start_dir);
                self.notify(ctx, "Settings saved");
            }
            Err(e) => self.notify(ctx, e),
        }
    }

    /// Unsaved Settings edits are dropped for what is on disk.
    // shortcut: a `--ui DIR` start folder is dropped with them, keep it apart if that matters.
    fn discard(&mut self) {
        self.settings = Settings::load().0;
        self.settings_dirty = false;
    }

    /// Light or dark from the sidebar or the top bar: kept at once, as the sidebar's state is.
    fn toggle_theme(&mut self, ctx: &egui::Context) {
        self.settings.dark = !self.settings.dark;
        let (mut disk, _) = Settings::load();
        disk.dark = self.settings.dark;
        if let Err(e) = disk.save() {
            self.notify(ctx, e);
        }
    }

    /// Above Settings' scrolling cards, so a jump is one click from anywhere on the page.
    fn settings_tabs(&mut self, ui: &mut Ui) {
        let p = self.palette;
        ui.horizontal(|ui| {
            for (section, (name, icon)) in SETTINGS_SECTIONS.into_iter().enumerate() {
                if ghost_button(ui, name, icon, &p).clicked() {
                    self.settings_jump = Some(section);
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ghost_button(ui, "Reset to defaults", Icon::Refresh, &p)
                    .on_hover_text("Fills in glint's defaults for the settings on this page. Nothing is kept until you save.")
                    .clicked()
                {
                    // Only what this page edits: ports, active versions and the data root stay.
                    let d = Settings::default();
                    self.settings = Settings {
                        dark: d.dark,
                        accent: d.accent,
                        font_scale: d.font_scale,
                        start_dir: d.start_dir,
                        dbx_path: d.dbx_path,
                        dbx_embed: d.dbx_embed,
                        dbx_close_with_glint: d.dbx_close_with_glint,
                        bg_image: d.bg_image,
                        bg_opacity: d.bg_opacity,
                        bg_dim: d.bg_dim,
                        tray: d.tray,
                        tray_close: d.tray_close,
                        ..self.settings.clone()
                    };
                    self.settings_dirty = true;
                }
            });
        });
    }

    /// Stays in view while Settings has edits that are not on disk yet.
    fn save_bar(&mut self, ui: &mut Ui) {
        let p = self.palette;
        ui.horizontal(|ui| {
            badge(ui, "Unsaved", p.warning_fill, &p);
            ui.label(RichText::new("You can see the changes now; they are kept after you save").color(p.muted).size(11.0));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let key = if cfg!(target_os = "macos") { "Cmd+S" } else { "Ctrl+S" };
                if primary_button(ui, "Save changes", Icon::Check, &p).on_hover_text(key).clicked() {
                    self.save(ui.ctx());
                }
                if ghost_button(ui, "Discard changes", Icon::Close, &p).clicked() {
                    self.discard();
                }
            });
        });
    }

    /// Writes only the update keys: other unsaved edits on the Settings page stay unsaved.
    fn save_update_settings(&mut self, ctx: &egui::Context) {
        let update = self.updater.settings().clone();
        self.settings.update = update.clone();
        self.applied.update = update.clone();
        let (mut disk, _) = Settings::load();
        disk.update = update;
        if let Err(e) = disk.save() {
            self.notify(ctx, e);
        }
    }

    fn open_dbx(&mut self, ctx: &egui::Context) {
        if self.dbx.running() {
            self.notify(ctx, "DBX is already running");
            return;
        }
        let cmd = if self.settings.dbx_path.trim().is_empty() {
            self.env.dbx_command()
        } else {
            dbx_gui_path(&self.settings.dbx_path, &self.env)
                .map(Command::new)
                .ok_or_else(|| String::from("The DBX executable set in Settings does not exist"))
        };
        match cmd.and_then(|cmd| self.dbx.launch(cmd)) {
            Ok(message) => {
                self.dbx_error = None;
                self.notify(ctx, message);
            }
            Err(e) => {
                self.dbx_error = Some(e.clone());
                self.notify(ctx, e);
            }
        }
    }

    /// Collapse or expand the sidebar (Ctrl+B / Cmd+B) and remember the choice.
    fn toggle_sidebar(&mut self, ctx: &egui::Context) {
        let collapsed = !self.settings.sidebar_collapsed;
        self.settings.sidebar_collapsed = collapsed;
        self.applied.sidebar_collapsed = collapsed;
        let (mut disk, _) = Settings::load();
        disk.sidebar_collapsed = collapsed;
        if let Err(e) = disk.save() {
            self.notify(ctx, e);
        }
    }

    /// Beside the logo: checks for a new glint. With one found it turns into Update (Restart
    /// once installed), which opens Settings at the Updates card.
    fn update_button(&mut self, ui: &mut Ui, compact: bool) {
        let p = self.palette;
        let offer = match self.updater.available() {
            Some(version) => Some(("Update", format!("glint {version} is available"))),
            None if self.updater.installed() => Some(("Restart", String::from("The update is installed: restart glint to use it"))),
            None => None,
        };
        if let Some((label, tip)) = offer {
            let button = if compact {
                badge(ui, "New", p.accent, &p).interact(Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand)
            } else {
                primary_button(ui, label, Icon::Download, &p)
            };
            if button.on_hover_text(tip).clicked() {
                self.page = Page::Settings;
                self.settings_jump = Some(SETTINGS_UPDATES);
            }
        } else if self.updater.busy() {
            ui.add_sized(Vec2::splat(34.0), egui::Spinner::new()).on_hover_text("Checking for updates");
        } else if topbar_button(ui, Icon::Refresh, &p, "Check for updates").clicked() {
            self.updater.check();
        }
    }

    fn sidebar(&mut self, ui: &mut Ui, width: f32, compact: bool) {
        let p = self.palette;
        let pad: i8 = if compact { 10 } else { 14 };
        Frame::new()
            .fill(p.sidebar)
            .inner_margin(Margin { left: pad, right: pad, top: 14, bottom: 12 })
            .show(ui, |ui| {
                ui.set_width(width - 2.0 * pad as f32);
                ui.set_height(ui.available_height());
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 3.0);

                if compact {
                    let (logo, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::hover());
                    theme::mascot(ui.painter(), logo.center(), 36.0, p.ink);
                    ui.vertical_centered(|ui| self.update_button(ui, true));
                } else {
                    ui.horizontal(|ui| {
                        let (logo, _) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::hover());
                        theme::mascot(ui.painter(), logo.center(), 44.0, p.ink);
                        ui.add_space(4.0);
                        ui.vertical(|ui| {
                            ui.label(RichText::new("glint").color(p.text).font(theme::bold(21.0)));
                            ui.label(RichText::new("local dev stack").color(p.muted).size(11.0));
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| self.update_button(ui, false));
                    });
                }
                ui.add_space(8.0);
                ui.separator();
                ui.add_space(4.0);

                // The nav scrolls on short windows so the theme toggle and version stay visible.
                let footer_h = if compact { 60.0 } else { 110.0 };
                let nav_h = (ui.available_height() - footer_h).max(60.0);
                // Shown without hovering: on a short window it is the only sign of more pages.
                ui.spacing_mut().scroll.dormant_handle_opacity = 0.6;
                ScrollArea::vertical()
                    .id_salt("glint-nav")
                    .max_height(nav_h)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                // Group headings no taller than their text, and rows that shrink before the nav
                // has to scroll: every page shows at the default window size.
                ui.spacing_mut().interact_size.y = 14.0;
                let headings = if compact { 64.0 } else { 128.0 };
                let row = ((nav_h - headings) / Page::ALL.len() as f32 - 3.0).clamp(30.0, 38.0);
                let mut last_group = "";
                for page in Page::ALL {
                    if page.group() != last_group {
                        last_group = page.group();
                        if compact {
                            ui.add_space(if page == Page::Dashboard { 2.0 } else { 6.0 });
                            if page != Page::Dashboard {
                                ui.separator();
                            }
                        } else {
                            ui.add_space(if page == Page::Dashboard { 2.0 } else { 8.0 });
                            ui.horizontal(|ui| {
                                ui.add_space(8.0);
                                ui.label(RichText::new(page.group()).color(p.muted).font(theme::bold(10.0)));
                            });
                            ui.add_space(1.0);
                        }
                    }
                    let active = self.page == page;
                    let (slot, response) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width(), row),
                        Sense::click(),
                    );
                    // Painted by hand: this is its name for a screen reader.
                    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, active, page.label()));
                    let mut rect = egui::Rect::from_min_size(slot.min, slot.size() - Vec2::splat(theme::DEPTH));
                    // Tab focus shows as hover does; Enter or Space then opens the page.
                    let hovered = response.hovered() || response.has_focus();
                    let pressed = response.is_pointer_button_down_on();
                    if active {
                        rect = theme::block(ui.painter(), rect, 12, p.accent, &p, hovered, pressed);
                    } else if hovered {
                        rect = theme::block(ui.painter(), rect, 12, p.card, &p, true, pressed);
                    }
                    let fg = if active { p.on_accent } else { p.text };
                    let icon_x = if compact { rect.center().x } else { rect.left() + 20.0 };
                    let icon_rect = egui::Rect::from_center_size(egui::pos2(icon_x, rect.center().y), Vec2::splat(16.0));
                    icons::paint(ui.painter(), icon_rect, page.icon(), fg, 1.8);
                    if !compact {
                        ui.painter().text(
                            egui::pos2(rect.left() + 38.0, rect.center().y),
                            Align2::LEFT_CENTER,
                            page.label(),
                            if active { theme::bold(14.0) } else { FontId::proportional(14.0) },
                            fg,
                        );
                    }
                    let response = if compact { response.on_hover_text(page.label()) } else { response };
                    if response
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        self.page = page;
                    }
                }

                    });
                let pad = (ui.available_height() - footer_h).max(0.0);
                ui.add_space(pad);
                ui.separator();
                ui.add_space(8.0);
                let label = if self.settings.dark { "Light mode" } else { "Dark mode" };
                let icon = if self.settings.dark { Icon::Sun } else { Icon::Moon };
                let (slot, response) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), 38.0),
                    Sense::click(),
                );
                let rect = theme::block(
                    ui.painter(),
                    egui::Rect::from_min_size(slot.min, slot.size() - Vec2::splat(theme::DEPTH)),
                    12,
                    if response.hovered() { p.hover } else { p.card },
                    &p,
                    response.hovered(),
                    response.is_pointer_button_down_on(),
                );
                let icon_rect = egui::Rect::from_center_size(
                    egui::pos2(rect.left() + 18.0, rect.center().y),
                    Vec2::splat(15.0),
                );
                let icon_rect = if compact { egui::Rect::from_center_size(rect.center(), Vec2::splat(15.0)) } else { icon_rect };
                icons::paint(ui.painter(), icon_rect, icon, p.text, 1.7);
                if !compact {
                    ui.painter().text(
                        egui::pos2(rect.left() + 34.0, rect.center().y),
                        Align2::LEFT_CENTER,
                        label,
                        theme::bold(13.0),
                        p.text,
                    );
                }
                let response = if compact { response.on_hover_text(label) } else { response };
                if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    self.toggle_theme(ui.ctx());
                }
                if compact {
                    return;
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add_space(4.0);
                    ui.label(RichText::new(format!("v{}", env!("CARGO_PKG_VERSION"))).color(p.muted).size(10.5));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(4.0);
                        ui.label(RichText::new(format!("{} · egui", std::env::consts::OS)).color(p.muted).size(10.5));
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
                    let tip = if self.settings.sidebar_collapsed { "Show sidebar" } else { "Hide sidebar" };
                    let key = if cfg!(target_os = "macos") { "Cmd+B" } else { "Ctrl+B" };
                    if topbar_button(ui, Icon::Sidebar, &p, &format!("{tip} ({key})")).clicked() {
                        self.toggle_sidebar(ui.ctx());
                    }
                    ui.add_space(10.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new(self.page.label()).color(p.text).font(theme::bold(21.0)));
                        ui.label(RichText::new(self.page.subtitle()).color(p.muted).size(11.5));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if topbar_button(ui, Icon::Settings, &p, "Settings").clicked() {
                            self.page = Page::Settings;
                        }
                        ui.add_space(4.0);
                        if topbar_button(
                            ui,
                            if self.settings.dark { Icon::Sun } else { Icon::Moon },
                            &p,
                            "Toggle theme",
                        )
                        .clicked()
                        {
                            self.toggle_theme(ui.ctx());
                        }
                        ui.add_space(8.0);
                        status_pill(ui, &p);
                        if self.page == Page::Database && dbx_gui_path(&self.settings.dbx_path, &self.env).is_some() {
                            ui.add_space(14.0);
                            self.dbx_controls(ui);
                        }
                    });
                });
            });
        ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top(), p.outline());
    }

    fn body(&mut self, ui: &mut Ui) {
        let p = self.palette;
        if self.page == Page::Database {
            // No scroll area or margins: DBX's window fills the whole page; its controls are in
            // the top bar.
            let dbx = dbx_gui_path(&self.settings.dbx_path, &self.env).is_some();
            let m = if dbx { 0 } else { 22 };
            Frame::new()
                .fill(p.bg)
                .inner_margin(Margin { left: m, right: m, top: if dbx { 0 } else { 14 }, bottom: if dbx { 0 } else { 18 } })
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    self.database(ui);
                });
            return;
        }
        {
            ScrollArea::vertical()
                // Per page: each keeps its own scroll position instead of inheriting the last one's.
                .id_salt(("glint-page-scroll", self.page.label()))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    Frame::new()
                        .fill(p.bg)
                        .inner_margin(Margin { left: 22, right: 22, top: 18, bottom: 22 })
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            self.env.instance_banner(ui, &p);
                            if self.env.blocker_banner(ui, &p, self.page == Page::Dashboard) {
                                self.page = Page::Ports;
                            }
                            match self.page {
                                Page::Dashboard => self.dashboard(ui),
                                Page::Database => self.database(ui),
                                Page::Terminal => self.terminal(ui),
                                Page::Services => self.services_page(ui),
                                Page::Ai => self.ai_page(ui),
                                Page::Api => self.api_page(ui),
                                Page::Environment => self.env.show_environment(ui, &p, &mut self.settings),
                                Page::Ports => self.env.show_ports(ui, &p, &mut self.settings),
                                Page::Sites => self.env.show_sites(ui, &p),
                                Page::Logs => self.env.show_logs(ui, &p),
                                Page::Mail => self.env.show_mail(ui, &p),
                                Page::Settings => self.settings_page(ui),
                                Page::Doctor => self.env.show_doctor(ui, &p),
                            }
                        });
                });
        }
    }

    fn global_keys(&mut self, ctx: &egui::Context) {
        // While a config file is open in the Environment editor, Ctrl+S saves that file instead.
        let editor = self.page == Page::Environment && self.env.editor_focus();
        let save = !editor && ctx.input(|i| i.modifiers.command && i.key_pressed(Key::S));
        // The same shortcuts typed while the embedded DBX has the keyboard (Windows hotkeys).
        let (dbx_sidebar, dbx_quit) = embed::take_hotkeys();
        let quit = dbx_quit || ctx.input(|i| i.modifiers.command && i.key_pressed(Key::Q));
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::B)) || dbx_sidebar {
            self.toggle_sidebar(ctx);
        }
        if save {
            self.save(ctx);
        }
        if quit {
            self.quit(ctx);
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
        // Where the embedded DBX window cannot have the toast cut out of it, the toast moves
        // up to the top bar; the DBX window would cover it at the bottom.
        let over_dbx = self.page == Page::Database
            && !embed::cuts_holes()
            && self.dbx.state(self.settings.dbx_embed) == embed::State::Embedded;
        let (align, offset) =
            if over_dbx { (Align2::RIGHT_TOP, Vec2::new(-20.0, 12.0)) } else { (Align2::RIGHT_BOTTOM, Vec2::new(-20.0, -18.0)) };
        egui::Area::new(egui::Id::new("glint-app-toast"))
            .order(egui::Order::Foreground)
            .anchor(align, offset)
            .show(ui.ctx(), |ui| {
                p.card_frame()
                    .inner_margin(Margin::symmetric(14, 10))
                    .show_glass(ui, &p, |ui| {
                        // Errors can be long: wrap instead of running off the window.
                        ui.set_max_width(460.0);
                        ui.add(egui::Label::new(RichText::new(text).color(p.text).font(theme::bold(12.5))).wrap());
                    });
            });
    }
}

impl eframe::App for App {
    /// Also runs while the window is hidden in the tray or minimized, where `ui` is not called:
    /// service restarts, site processes and `glint env` sync must keep going then.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.services.tick(ctx, self.page == Page::Services);
        self.env.sync_external(&mut self.settings, ctx);
        self.env.tick(ctx);
        self.tray_tick(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if let Some(message) = self.backdrop.sync(&ctx, &mut self.settings) {
            self.notify(&ctx, message);
        }
        self.apply_if_changed(&ctx);
        if self.page == Page::Database && !self.dbx_launched {
            self.dbx_launched = true;
            self.open_dbx(&ctx);
        }
        self.hurl.tick(&ctx);
        self.updater.tick(&ctx);
        if let Some(text) = self.updater.take_toast() {
            self.notify(&ctx, text);
        }
        if let Some(text) = self.env.take_toast() {
            self.notify(&ctx, text);
        }
        if self.updater.settings_changed() {
            self.save_update_settings(&ctx);
        }
        self.global_keys(&ctx);

        let p = self.palette;
        self.backdrop.paint(ui.painter(), ui.max_rect(), &self.settings);
        let t = ctx.animate_bool_with_time(egui::Id::new("glint-sidebar-anim"), self.settings.sidebar_collapsed, 0.15);
        let width = egui::lerp(280.0..=72.0, t);
        let side = egui::Panel::left("glint-sidebar")
            .exact_size(width)
            .resizable(false)
            .frame(Frame::new().fill(p.sidebar))
            .show(ui, |ui| self.sidebar(ui, width, t > 0.5))
            .response
            .rect;
        egui::CentralPanel::default()
            .frame(Frame::new().fill(p.bg).inner_margin(0))
            .show(ui, |ui| {
                egui::Panel::top("glint-topbar")
                    .exact_size(66.0)
                    .frame(Frame::new().fill(p.bg).inner_margin(0))
                    .show(ui, |ui| self.topbar(ui));
                if self.page == Page::Settings {
                    egui::Panel::top("glint-settings-tabs")
                        .frame(Frame::new().fill(p.bg).inner_margin(Margin { left: 22, right: 22, top: 12, bottom: 4 }))
                        .show(ui, |ui| self.settings_tabs(ui));
                }
                if self.page == Page::Settings && self.settings_dirty {
                    egui::Panel::bottom("glint-save-bar")
                        .frame(Frame::new().fill(p.sidebar).inner_margin(Margin { left: 22, right: 22, top: 10, bottom: 10 }))
                        .show(ui, |ui| self.save_bar(ui));
                }
                self.body(ui);
            });
        ui.painter().vline(side.right(), side.y_range(), p.outline());
        self.toast(ui);
        theme::focus_ring(&ctx, &p);
        self.tick_dbx(&ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.dbx.shutdown(self.settings.dbx_close_with_glint);
    }
}

impl App {
    /// Places, hides or detaches the DBX window after the page laid out its slot this frame.
    fn tick_dbx(&mut self, ctx: &egui::Context) {
        let ppp = ctx.pixels_per_point();
        let px_rect = |r: egui::Rect| {
            let px = |v: f32| (v * ppp).round() as i32;
            [px(r.min.x), px(r.min.y), px(r.max.x) - px(r.min.x), px(r.max.y) - px(r.min.y)]
        };
        let slot = self.dbx_slot.take().filter(|_| self.page == Page::Database);
        // Toasts, tooltips, menus and modals over the DBX area: cut out of DBX's window so they
        // stay visible (a child window always paints over its parent). Margin for shadows.
        let mut holes: Vec<[i32; 4]> = slot
            .map(|slot| {
                ctx.memory(|m| {
                    m.areas()
                        .visible_layer_ids()
                        .into_iter()
                        .filter(|layer| layer.order != egui::Order::Background)
                        .filter_map(|layer| m.area_rect(layer.id))
                        .map(|r| r.expand(6.0))
                        .filter(|r| r.intersects(slot))
                        .map(px_rect)
                        .collect()
                })
            })
            .unwrap_or_default();
        holes.sort_unstable();
        self.dbx.tick(slot.map(px_rect), &holes, self.settings.dbx_embed);
        if let Some(note) = self.dbx.note.take() {
            self.notify(ctx, note.clone());
            self.dbx_error = Some(note);
        }
        if self.dbx.state(self.settings.dbx_embed) == embed::State::Orphaned {
            // Notices when that windowless DBX goes away (quit from its tray icon).
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        } else if self.dbx.running() {
            // Polls for DBX's window, its exit, and DBX moving itself inside the page.
            let starting = self.dbx.state(self.settings.dbx_embed) == embed::State::Starting;
            // While starting, DBX's window exists hidden for about a second: grab it before it shows.
            ctx.request_repaint_after(std::time::Duration::from_millis(if starting { 100 } else { 500 }));
        }
    }
}

/// Window and taskbar icon: the crab logo (assets/logo-256.png, generated by scripts/make_icons.py).
fn window_icon() -> egui::IconData {
    match image::load_from_memory(include_bytes!("../assets/logo-256.png")) {
        Ok(img) => {
            let rgba = img.to_rgba8();
            egui::IconData { width: rgba.width(), height: rgba.height(), rgba: rgba.into_raw() }
        }
        Err(_) => egui::IconData::default(),
    }
}

fn status_pill(ui: &mut Ui, p: &Palette) {
    badge(ui, if p.dark { "Dark" } else { "Light" }, p.accent, p);
}

fn topbar_button(ui: &mut Ui, icon: Icon, p: &Palette, tip: &str) -> egui::Response {
    let (slot, response) = ui.allocate_exact_size(Vec2::splat(34.0 + theme::DEPTH), Sense::click());
    let hovered = response.hovered();
    let face = theme::block(
        ui.painter(),
        egui::Rect::from_min_size(slot.min, Vec2::splat(34.0)),
        10,
        if hovered { p.hover } else { p.card },
        p,
        hovered,
        response.is_pointer_button_down_on(),
    );
    icons::paint(
        ui.painter(),
        egui::Rect::from_center_size(face.center(), Vec2::splat(16.0)),
        icon,
        p.text,
        1.7,
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip)
}

/// Paints an outlined status pill whose right edge sits at `right_center`; returns its rect.
fn paint_badge(painter: &egui::Painter, right_center: egui::Pos2, text: &str, fill: Color32, p: &Palette) -> egui::Rect {
    let galley = painter.layout_no_wrap(text.to_string(), theme::bold(11.0), p.on_accent);
    let size = galley.size() + Vec2::new(20.0, 6.0);
    let rect = egui::Rect::from_min_size(
        egui::pos2(right_center.x - size.x - 2.0, right_center.y - size.y / 2.0 - 1.0),
        size,
    );
    painter.rect_filled(rect.translate(Vec2::splat(2.0)), CornerRadius::same(255), p.ink);
    painter.rect(rect, CornerRadius::same(255), fill, Stroke::new(2.0, p.ink), egui::StrokeKind::Inside);
    painter.galley(rect.center() - galley.size() / 2.0, galley, p.on_accent);
    rect
}

/// Chunky outlined status pill ("Running", "Stopped"); the text carries the state, colour backs it up.
fn badge(ui: &mut Ui, text: &str, fill: Color32, p: &Palette) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(text.to_string(), theme::bold(11.0), p.on_accent);
    let (rect, response) = ui.allocate_exact_size(galley.size() + Vec2::new(22.0, 8.0), Sense::hover());
    paint_badge(ui.painter(), egui::pos2(rect.right(), rect.center().y), text, fill, p);
    response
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
        let running = self.env.stack_running();
        let sites = self.env.hurl_sites();
        let engines = self.env.installed_count();
        let mut go: Option<Page> = None;
        if self.env.sites_banner(ui, &p) {
            go = Some(Page::Environment);
        }
        if self.env.any_ssl_site() {
            self.env.ca_banner(ui, &p);
        }
        p.card_frame()
            .inner_margin(20)
            .show_glass(ui, &p, |ui| {
                ui.set_height(148.0);
                let rect = ui.max_rect();
                let painter = ui.painter();
                let center = egui::pos2(rect.right() - 96.0, rect.center().y);
                painter.circle(center, 62.0, p.accent_soft, Stroke::new(2.0, p.ink));
                theme::mascot(painter, center, 112.0, p.ink);
                ui.vertical(|ui| {
                    ui.set_max_width((rect.width() - 190.0).max(200.0));
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Local dev stack").color(p.text).font(theme::bold(24.0)));
                        ui.add_space(6.0);
                        if running {
                            badge(ui, "Running", p.success_fill, &p);
                        } else {
                            badge(ui, "Stopped", p.idle_fill, &p);
                        }
                    });
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new("Apache, PHP and MySQL for your *.test sites, plus local services and tooling.")
                            .color(p.muted)
                            .size(12.0),
                    );
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        if running {
                            if primary_button(ui, "Stop stack", Icon::Close, &p).clicked() {
                                self.env.stop_stack();
                                self.notify(ui.ctx(), "Stack stopped");
                            }
                        } else if primary_button(ui, "Start stack", Icon::Play, &p).clicked() {
                            match self.env.start_stack() {
                                Ok(()) => self.notify(ui.ctx(), "Stack started"),
                                Err(e) => self.notify(ui.ctx(), e),
                            }
                        }
                        if ghost_button(ui, "Add site", Icon::Plus, &p).clicked() {
                            self.env.begin_add_site();
                            go = Some(Page::Sites);
                        }
                        if ghost_button(ui, "Import sites", Icon::Download, &p).on_hover_text("From Laragon, FlyEnv or Herd").clicked() {
                            self.env.open_import();
                            go = Some(Page::Environment);
                        }
                    });
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!("Signed in as {}", user_name()))
                            .color(p.faint)
                            .size(10.5),
                    );
                });
            });

        ui.add_space(12.0);
        let width = (ui.available_width() - 36.0) / 4.0;
        let up = self.services.up_count();
        let managed = self.services.len();
        let dbx = if dbx_gui_path(&self.settings.dbx_path, &self.env).is_some() { "Ready" } else { "Missing" };
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            stat_card(ui, width, Icon::Layers, "Engines", &engines.to_string(), "installed versions", &p);
            stat_card(ui, width, Icon::Link, "Sites", &sites.len().to_string(), "local *.test hosts", &p);
            stat_card(ui, width, Icon::Server, "Services", &format!("{up} / {managed}"), "listening locally", &p);
            stat_card(ui, width, Icon::Database, "DBX", dbx, "database desktop app", &p);
        });
        self.meter.poll(ui.ctx(), self.env.service_pids());
        if !self.meter.rows.is_empty() {
            ui.add_space(12.0);
            usage_card(ui, &self.meter.rows, &p);
        }
        ui.add_space(8.0);
        let mut open_url: Option<String> = None;
        card(ui, &p, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| card_title(ui, "Sites", "Open a site in the browser", &p));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ghost_button(ui, "Manage sites", Icon::Settings, &p).clicked() {
                        go = Some(Page::Sites);
                    }
                });
            });
            ui.add_space(8.0);
            if sites.is_empty() {
                empty_hint(ui, Icon::Link, "No sites yet", "Add one, or import them from Laragon, FlyEnv or Herd.", &p);
            }
            for (host, root, url) in sites.iter().take(6) {
                if quick_row(ui, host, root, Icon::External, &p).clicked() {
                    open_url = Some(url.clone());
                }
            }
            if sites.len() > 6 {
                ui.add_space(4.0);
                ui.label(RichText::new(format!("{} more on the Sites page", sites.len() - 6)).color(p.faint).size(10.5));
            }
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
                        .size(10.5),
                    );
                }
            }
        });
        let opened = match (open_url, open_project) {
            (Some(url), _) => open_path(Path::new(&url)),
            (None, Some(path)) => open_path(&path),
            (None, None) => Ok(()),
        };
        if let Err(e) = opened {
            self.notify(ui.ctx(), e);
        }
        if let Some(page) = go {
            self.page = page;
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
            Some(AiAction::Mcp(client, add)) => {
                let (Some(file), Some(exe)) = (self.ai.config_path(client), self.ai.exe.clone()) else { return };
                let text = match ai::set_glint_server(&file, add.then(|| ai::glint_entry(&exe))) {
                    Ok(()) if add => format!("glint added to {client}; restart {client} to load it"),
                    Ok(()) => format!("glint removed from {client}"),
                    Err(e) => e,
                };
                self.notify(ui.ctx(), text);
                self.ai = AiState::scan();
            }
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
        let hurl_exe = self.env.active_exe(env::Kind::Hurl);
        let sites: Vec<hurlpage::HurlSite> = self
            .env
            .hurl_sites()
            .into_iter()
            .map(|(host, root, base_url)| hurlpage::HurlSite { host, root, base_url })
            .collect();
        match self.hurl.show(ui, &p, hurl_exe.as_deref(), &sites) {
            Some(hurlpage::HurlAction::InstallHurl) => self.env.request_install(env::Kind::Hurl),
            Some(hurlpage::HurlAction::OpenFile(path)) | Some(hurlpage::HurlAction::OpenFolder(path)) => {
                if let Err(e) = open_path(&path) {
                    self.notify(ui.ctx(), e);
                }
            }
            None => {}
        }
    }

    fn database(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let path = dbx_gui_path(&self.settings.dbx_path, &self.env);
        if path.is_some() {
            self.dbx_host(ui);
            return;
        }
        card(ui, &p, |ui| {
            ui.set_width(ui.available_width());
            card_title(ui, "DBX desktop", "Schema browsing and queries open in the external DBX application", &p);
            ui.add_space(14.0);
            egui::Grid::new("dbx-launcher-grid")
                .num_columns(2)
                .min_col_width(200.0)
                .spacing([22.0, 12.0])
                .show(ui, |ui| {
                    setting_label(ui, "Executable", "Settings override, else glint's active DBX (Environment)", &p);
                    match &path {
                        Some(path) => {
                            let text = path.display().to_string();
                            ui.add(egui::Label::new(RichText::new(&text).font(FontId::monospace(11.5)).color(p.text)).truncate())
                                .on_hover_text(text);
                        }
                        None => {
                            badge(ui, "Not found", p.danger_fill, &p);
                        }
                    }
                    ui.end_row();
                });
            if let Some(error) = &self.dbx_error {
                ui.add_space(8.0);
                ui.label(RichText::new(error).color(p.danger).size(11.0));
            }
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                if path.is_none() && self.settings.dbx_path.trim().is_empty() {
                    match self.env.job_status(env::Kind::Dbx) {
                        Some(status) => {
                            ui.label(RichText::new(format!("Installing DBX {status}")).color(p.muted).size(11.0));
                        }
                        None => {
                            if primary_button(ui, "Install DBX", Icon::Download, &p).clicked() {
                                if let Err(e) = self.env.install_latest(env::Kind::Dbx) {
                                    self.notify(ui.ctx(), e);
                                }
                            }
                            if let Some(e) = self.env.last_error() {
                                ui.label(RichText::new(e).color(p.danger).size(11.0));
                            }
                        }
                    }
                } else if primary_button(ui, "Open DBX", Icon::Database, &p).clicked() {
                    self.open_dbx(ui.ctx());
                }
                if ghost_button(ui, "Set executable", Icon::Settings, &p).clicked() {
                    self.page = Page::Settings;
                }
            });
        });
    }

    /// DBX's state and buttons, in the top bar (right to left) while the Database page is up.
    fn dbx_controls(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let state = self.dbx.state(self.settings.dbx_embed);
        self.dbx_buttons(ui, state);
        ui.add_space(6.0);
        let (text, fill) = match state {
            embed::State::Idle => ("Not running", p.idle_fill),
            embed::State::Starting => ("Starting", p.warning_fill),
            embed::State::Embedded => ("Embedded", p.success_fill),
            embed::State::OwnWindow => ("Own window", p.accent),
            embed::State::Orphaned => ("No window", p.danger_fill),
        };
        badge(ui, text, fill, &p);
    }

    fn dbx_buttons(&mut self, ui: &mut Ui, state: embed::State) {
        let p = self.palette;
        let embed = self.settings.dbx_embed;
        let unsupported = embed::unsupported();
        if state == embed::State::Orphaned {
            if self.dbx.orphan().is_some_and(|(_, ours)| ours)
                && primary_button(ui, "Restart DBX", Icon::Refresh, &p)
                    .on_hover_text("Stop the DBX left without a window and start it again")
                    .clicked()
            {
                match self.dbx.stop_orphan() {
                    Ok(()) => self.open_dbx(ui.ctx()),
                    Err(e) => self.notify(ui.ctx(), e),
                }
            }
            return;
        }
        if state == embed::State::Idle {
            if primary_button(ui, "Launch DBX", Icon::Database, &p).clicked() {
                self.open_dbx(ui.ctx());
            }
            return;
        }
        if ghost_button(ui, "Close DBX", Icon::Close, &p).clicked() {
            self.dbx.close();
        }
        if ghost_button(ui, "Relaunch", Icon::Refresh, &p).on_hover_text("Stop DBX and start it again").clicked() {
            self.dbx.kill();
            self.open_dbx(ui.ctx());
        }
        if embed && unsupported.is_none() {
            if self.dbx.detached() {
                if ghost_button(ui, "Reattach", Icon::Download, &p).on_hover_text("Show DBX inside this page").clicked() {
                    self.dbx.set_detached(false);
                }
            } else if ghost_button(ui, "Open in own window", Icon::External, &p)
                .on_hover_text("Detach DBX from glint")
                .clicked()
            {
                self.dbx.set_detached(true);
            }
        }
    }

    /// The rect that DBX's window fills, or a note where it cannot.
    fn dbx_host(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let embed = self.settings.dbx_embed;
        let state = self.dbx.state(embed);
        let unsupported = embed::unsupported();
        let rect = ui.available_rect_before_wrap();
        ui.allocate_rect(rect, Sense::hover());
        ui.painter().rect_filled(rect, CornerRadius::ZERO, p.card);
        let note = match state {
            embed::State::Idle => self.dbx_error.clone().unwrap_or_else(|| String::from("DBX is not running")),
            embed::State::Starting => String::from("Starting DBX..."),
            embed::State::Embedded => String::new(),
            embed::State::Orphaned => self.dbx.orphan().map(|(text, _)| text).unwrap_or_default(),
            embed::State::OwnWindow if self.dbx.detached() => String::from("DBX is in its own window. Reattach shows it here again."),
            embed::State::OwnWindow => match unsupported {
                Some(reason) => format!("{reason}, so DBX opens in its own window beside glint."),
                None if !embed => String::from("Embedding is off in Settings; DBX runs in its own window."),
                None => String::from("DBX's window was not found, so it stays in its own window."),
            },
        };
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, note, FontId::proportional(13.0), p.muted);
        self.dbx_slot = Some(rect);
    }

    fn terminal(&mut self, ui: &mut Ui) {
        let p = self.palette;
        card(ui, &p, |ui| {
            ui.set_width(ui.available_width());
            card_title(ui, "Terminal", "Open a shell in the start folder", &p);
            ui.add_space(10.0);
            Frame::new()
                .fill(p.field)
                .stroke(Stroke::new(2.0, p.ink))
                .corner_radius(10)
                .inner_margin(10)
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(self.settings.start_dir.display().to_string())
                            .font(FontId::monospace(11.5))
                            .color(p.text),
                    );
                });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if primary_button(ui, "Open terminal", Icon::Terminal, &p).clicked() {
                    let cwd = self.settings.start_dir.clone();
                    match spawn_terminal(&cwd, &[], &[]) {
                        Ok(()) => self.notify(ui.ctx(), "Terminal launched"),
                        Err(e) => self.notify(ui.ctx(), e),
                    }
                }
                if ghost_button(ui, "Copy path", Icon::Copy, &p).clicked() {
                    ui.ctx().copy_text(self.settings.start_dir.display().to_string());
                    self.notify(ui.ctx(), "Path copied");
                }
            });
            ui.add_space(14.0);
            ui.label(RichText::new("Suggested commands").color(p.muted).size(11.5));
            ui.add_space(6.0);
            for cmd in ["glint -lah", "glint -lR .", "dbx doctor"] {
                Frame::new()
                    .fill(p.field)
                    .stroke(Stroke::new(2.0, p.ink))
                    .corner_radius(10)
                    .inner_margin(Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        // A fixed-height row: the text centres against the button instead of the default row height.
                        let row = Vec2::new(ui.available_width(), 32.0 + theme::DEPTH);
                        ui.allocate_ui_with_layout(row, Layout::left_to_right(Align::Center), |ui| {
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
        });
    }

    /// The section tab that was clicked scrolls its card to the top, once.
    fn settings_anchor(&mut self, ui: &Ui, section: usize) {
        if self.settings_jump == Some(section) {
            self.settings_jump = None;
            ui.scroll_to_cursor(Some(Align::TOP));
        }
    }

    fn settings_page(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let before = self.settings.clone();
        let mut pick_error = None;
        let dropped = ui.input(|i| {
            i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).find(|path| backdrop::is_image(path))
        });
        if let Some(path) = dropped {
            self.settings.bg_image = path.display().to_string();
        }
        self.settings_anchor(ui, 0);

        card(ui, &p, |ui| {
            ui.set_width(ui.available_width());
            card_title(ui, "Appearance", "Theme, accent and text size", &p);
            ui.add_space(10.0);
            egui::Grid::new("appearance-grid")
                .num_columns(2)
                .min_col_width(200.0)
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
                            let (rect, response) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::click());
                            if selected {
                                ui.painter().circle_stroke(rect.center(), 14.0, Stroke::new(2.5, p.ink));
                            }
                            ui.painter().circle(rect.center(), if selected { 9.0 } else { 10.0 }, accent.color, Stroke::new(2.0, p.ink));
                            if response.clicked() {
                                self.settings.accent = idx;
                            }
                            response.on_hover_text(accent.name).on_hover_cursor(egui::CursorIcon::PointingHand);
                        }
                    });
                    ui.end_row();

                    setting_label(ui, "Background", "Scene, your own image, or none", &p);
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            let mut choices = vec![("", "Auto", Icon::Sun)];
                            choices.extend(backdrop::Scene::ALL.map(|s| (s.setting(), s.label(), Icon::Pictures)));
                            choices.push(("none", "None", Icon::Close));
                            for (value, label, icon) in choices {
                                if segment(ui, label, icon, self.settings.bg_image == value, &p).clicked() {
                                    self.settings.bg_image = value.to_string();
                                }
                            }
                            let custom = backdrop::is_custom(&self.settings.bg_image);
                            let label = if self.backdrop.picking() { "Choosing…" } else { "Choose image…" };
                            if segment(ui, label, Icon::Folder, custom, &p).clicked() {
                                self.backdrop.choose(ui.ctx());
                            }
                        });
                        let hint = if backdrop::is_custom(&self.settings.bg_image) {
                            self.settings.bg_image.clone()
                        } else {
                            String::from("Tip: drop a PNG, JPG or WebP file on this page")
                        };
                        ui.add(egui::Label::new(RichText::new(hint).color(p.faint).size(10.5)).truncate());
                    });
                    ui.end_row();

                    let glass = self.settings.bg_image != "none";
                    setting_label(ui, "Panel opacity", "Cards, sidebar and inputs over the background", &p);
                    ui.add_enabled(glass, egui::Slider::new(&mut self.settings.bg_opacity, 0.8..=1.0).fixed_decimals(2));
                    ui.end_row();

                    setting_label(ui, "Background dim", "Raised automatically when text would get hard to read", &p);
                    ui.horizontal(|ui| {
                        ui.add_enabled(glass, egui::Slider::new(&mut self.settings.bg_dim, 0.0..=0.9).fixed_decimals(2));
                        if glass {
                            let used = self.backdrop.scrim(&self.settings);
                            ui.label(RichText::new(format!("in use: {:.0}%", used * 100.0)).color(p.faint).size(10.5));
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
                });
        });
        ui.add_space(12.0);

        self.settings_anchor(ui, 1);
        card(ui, &p, |ui| {
            ui.set_width(ui.available_width());
            card_title(ui, "Workspace", "Start folder for projects and the Terminal page, and where glint keeps its settings", &p);
            ui.add_space(10.0);
            egui::Grid::new("files-grid")
                .num_columns(2)
                .min_col_width(200.0)
                .spacing([22.0, 14.0])
                .show(ui, |ui| {
                    setting_label(ui, "Start directory", "Validated on save", &p);
                    ui.vertical(|ui| {
                        let mut text = self.settings.start_dir.display().to_string();
                        ui.horizontal(|ui| {
                            let edit = ui.add(
                                TextEdit::singleline(&mut text)
                                    .desired_width((ui.available_width() - 110.0).clamp(160.0, 340.0))
                                    .font(FontId::monospace(11.5))
                                    .hint_text("/home/user"),
                            );
                            let picked = browse(ui, &p, &mut self.start_pick, Pick::Folder { title: "Start directory" }, &mut text);
                            if edit.changed() || picked == Ok(true) {
                                self.settings.start_dir = PathBuf::from(&text);
                            }
                            if let Err(e) = picked {
                                pick_error = Some(e);
                            }
                        });
                        if canonical_dir(&self.settings.start_dir).is_none() {
                            ui.label(RichText::new("Directory does not exist").color(p.warning).size(10.0));
                        }
                    });
                    ui.end_row();

                    setting_label(ui, "Settings file", "Plain text; glint reads it when it starts", &p);
                    ui.vertical(|ui| {
                        ui.label(RichText::new(config_path().display().to_string()).monospace().color(p.muted).size(10.5));
                        if ghost_button(ui, "Open folder", Icon::Folder, &p).clicked() {
                            if let Some(folder) = config_path().parent() {
                                if let Err(e) = open_path(folder) {
                                    pick_error = Some(e);
                                }
                            }
                        }
                    });
                    ui.end_row();
                });
        });
        ui.add_space(12.0);

        self.settings_anchor(ui, 2);
        card(ui, &p, |ui| {
            ui.set_width(ui.available_width());
            card_title(ui, "Tray and login", "Keep glint and its services running in the background", &p);
            ui.add_space(10.0);
            egui::Grid::new("tray-grid")
                .num_columns(2)
                .min_col_width(200.0)
                .spacing([22.0, 14.0])
                .show(ui, |ui| {
                    setting_label(ui, "Tray", "Open, Start all, Stop all and Quit", &p);
                    ui.vertical(|ui| {
                        ui.checkbox(&mut self.settings.tray, "Show glint in the tray");
                        if let Some(note) = &self.tray_note {
                            ui.label(RichText::new(note).color(p.faint).size(10.0));
                        }
                    });
                    ui.end_row();

                    setting_label(ui, "On close", "Services keep running while the window is hidden", &p);
                    ui.add_enabled(
                        self.tray.shown(),
                        egui::Checkbox::new(&mut self.settings.tray_close, "Keep running in the tray when the window is closed"),
                    );
                    ui.end_row();

                    setting_label(ui, "Login", "Starts hidden in the tray, or minimized without it", &p);
                    let mut on = self.login_on;
                    if ui.checkbox(&mut on, "Start glint when I log in").changed() {
                        self.set_login(ui.ctx(), on);
                    }
                    ui.end_row();

                    if let Some(layout) = self.installed.clone() {
                        setting_label(ui, "Installed", "Sites, engines, databases and settings are kept", &p);
                        ui.vertical(|ui| {
                            ui.label(RichText::new(layout.exe.display().to_string()).color(p.faint).size(10.0));
                            if !self.uninstall_confirm {
                                if ghost_button(ui, "Uninstall glint…", Icon::Trash, &p).clicked() {
                                    self.uninstall_confirm = true;
                                }
                                return;
                            }
                            ui.horizontal_wrapped(|ui| {
                                badge(ui, "Confirm", p.danger_fill, &p);
                                ui.label(RichText::new("Remove glint, its shortcuts and login entry, then quit?").color(p.text).size(11.0));
                                if action_button(ui, "Uninstall", Icon::Trash, true, &p, true).clicked() {
                                    self.uninstall_confirm = false;
                                    match install::uninstall(&layout) {
                                        Ok(()) => self.quit(ui.ctx()),
                                        Err(e) => self.notify(ui.ctx(), e),
                                    }
                                }
                                if ghost_button(ui, "Cancel", Icon::Close, &p).clicked() {
                                    self.uninstall_confirm = false;
                                }
                            });
                        });
                        ui.end_row();
                    }
                });
        });
        ui.add_space(12.0);

        self.settings_anchor(ui, 3);
        card(ui, &p, |ui| {
            ui.set_width(ui.available_width());
            card_title(ui, "Database app (DBX)", "The desktop application the Database page opens", &p);
            ui.add_space(10.0);
            egui::Grid::new("dbx-grid")
                .num_columns(2)
                .min_col_width(200.0)
                .spacing([22.0, 14.0])
                .show(ui, |ui| {
                    setting_label(ui, "Path", "Empty means glint's active DBX from the Environment page", &p);
                    ui.vertical(|ui| {
                        let mut path = self.settings.dbx_path.clone();
                        ui.horizontal(|ui| {
                            let edit = ui.add(
                                TextEdit::singleline(&mut path)
                                    .desired_width((ui.available_width() - 110.0).clamp(160.0, 340.0))
                                    .font(FontId::monospace(11.5))
                                    .hint_text("empty = glint's DBX"),
                            );
                            // Linux and macOS programs have no extension to filter on.
                            let exts: &'static [&'static str] = if cfg!(windows) { &["exe"] } else { &[] };
                            let picked = browse(ui, &p, &mut self.dbx_pick, Pick::File { title: "DBX executable", label: "Programs", exts }, &mut path);
                            if edit.changed() || picked == Ok(true) {
                                self.settings.dbx_path = path.clone();
                            }
                            if let Err(e) = picked {
                                pick_error = Some(e);
                            }
                        });
                        ui.label(
                            RichText::new(match dbx_gui_path(&self.settings.dbx_path, &self.env) {
                                Some(b) => format!("Resolved: {}", b.display()),
                                None => String::from("No DBX executable resolved"),
                            })
                            .color(p.faint)
                            .size(10.0),
                        );
                    });
                    ui.end_row();

                    setting_label(ui, "Embed", "Show DBX inside the Database page (Windows, Linux X11)", &p);
                    ui.vertical(|ui| {
                        ui.checkbox(&mut self.settings.dbx_embed, "Embed DBX inside glint");
                        if let Some(reason) = embed::unsupported() {
                            ui.label(RichText::new(format!("{reason}; DBX uses its own window")).color(p.faint).size(10.0));
                        }
                    });
                    ui.end_row();

                    setting_label(ui, "On exit", "Applies to the DBX that glint started", &p);
                    ui.checkbox(&mut self.settings.dbx_close_with_glint, "Close DBX with glint");
                    ui.end_row();
                });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ghost_button(ui, "Open DBX now", Icon::Database, &p).clicked() {
                    self.open_dbx(ui.ctx());
                }
            });
        });
        ui.add_space(14.0);
        if let Some(e) = pick_error {
            self.notify(ui.ctx(), e);
        }
        self.settings_anchor(ui, SETTINGS_UPDATES);
        match self.updater.show(ui, &p) {
            Some(update::UpdateAction::OpenUrl(url)) => {
                if let Err(e) = open_path(Path::new(&url)) {
                    self.notify(ui.ctx(), e);
                }
            }
            Some(update::UpdateAction::StopStackThenApply) => {
                self.env.stop_stack();
                self.updater.apply();
            }
            Some(update::UpdateAction::Restart) => match update::relaunch() {
                Ok(()) => self.quit(ui.ctx()),
                Err(e) => self.notify(ui.ctx(), e),
            },
            None => {}
        }
        if self.settings != before {
            self.settings_dirty = true;
        }
    }
}

/// Settings' cards in page order, as its jump tabs name them.
const SETTINGS_SECTIONS: [(&str, Icon); 5] = [
    ("Appearance", Icon::Image),
    ("Workspace", Icon::Folder),
    ("Tray and login", Icon::Desktop),
    ("Database app", Icon::Database),
    ("Updates", Icon::Download),
];
const SETTINGS_UPDATES: usize = 4;

// __UI_HELPERS__

fn card<R>(ui: &mut Ui, p: &Palette, add: impl FnOnce(&mut Ui) -> R) -> R {
    p.card_frame().inner_margin(16).show_glass(ui, p, add).inner
}

fn card_title(ui: &mut Ui, title: &str, subtitle: &str, p: &Palette) {
    ui.label(RichText::new(title).color(p.text).font(theme::bold(15.5)));
    ui.label(RichText::new(subtitle).color(p.muted).size(11.0));
}

fn setting_label(ui: &mut Ui, title: &str, subtitle: &str, p: &Palette) {
    ui.vertical(|ui| {
        ui.label(RichText::new(title).color(p.text).font(theme::bold(12.5)));
        ui.label(RichText::new(subtitle).color(p.faint).size(10.5));
    });
}

fn action_button(ui: &mut Ui, label: &str, icon: Icon, primary: bool, p: &Palette, enabled: bool) -> egui::Response {
    let font = theme::bold(12.5);
    let galley = ui.painter().layout_no_wrap(label.to_string(), font.clone(), p.text);
    let width = galley.size().x + 44.0;
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (slot, response) = ui.allocate_exact_size(Vec2::new(width, 32.0) + Vec2::splat(theme::DEPTH), sense);
    let rect = egui::Rect::from_min_size(slot.min, Vec2::new(width, 32.0));
    let hovered = enabled && response.hovered();
    let rect = if enabled {
        let fill = match (primary, hovered) {
            (true, _) => p.accent,
            (false, true) => p.hover,
            (false, false) => p.card,
        };
        theme::block(ui.painter(), rect, 10, fill, p, hovered, response.is_pointer_button_down_on())
    } else {
        ui.painter().rect(rect, CornerRadius::same(10), p.field, Stroke::new(2.0, p.border), egui::StrokeKind::Inside);
        rect
    };
    let fg = if !enabled {
        p.faint
    } else if primary {
        p.on_accent
    } else {
        p.text
    };
    let icon_rect = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 16.0, rect.center().y),
        Vec2::splat(14.0),
    );
    icons::paint(ui.painter(), icon_rect, icon, fg, 1.7);
    ui.painter().text(
        egui::pos2(rect.left() + 28.0, rect.center().y),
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

/// "Browse" beside a path field: the dialog opens at the field's folder on a worker thread and
/// its pick replaces the text; a cancel leaves it. `Ok(true)` on the frame the field changed.
fn browse(ui: &mut Ui, p: &Palette, job: &mut PickJob, what: Pick<'static>, field: &mut String) -> Result<bool, String> {
    if action_button(ui, "Browse", Icon::Folder, false, p, !job.busy()).clicked() {
        job.open(ui.ctx(), what, field);
    }
    match job.take() {
        Some(Ok(path)) => {
            *field = path.display().to_string();
            Ok(true)
        }
        Some(Err(e)) => Err(e),
        None => Ok(false),
    }
}

fn segment(ui: &mut Ui, label: &str, icon: Icon, selected: bool, p: &Palette) -> egui::Response {
    let font = theme::bold(12.0);
    let galley = ui.painter().layout_no_wrap(label.to_string(), font.clone(), p.text);
    let width = galley.size().x + 40.0;
    let (slot, response) = ui.allocate_exact_size(Vec2::new(width, 30.0) + Vec2::splat(theme::DEPTH), Sense::click());
    let hovered = response.hovered();
    let fill = if selected {
        p.accent
    } else if hovered {
        p.hover
    } else {
        p.card
    };
    // A selected segment stays pushed into its shadow, like a latched toggle.
    let rect = theme::block(
        ui.painter(),
        egui::Rect::from_min_size(slot.min, Vec2::new(width, 30.0)),
        10,
        fill,
        p,
        hovered,
        selected || response.is_pointer_button_down_on(),
    );
    let fg = if selected { p.on_accent } else { p.text };
    icons::paint(
        ui.painter(),
        egui::Rect::from_center_size(egui::pos2(rect.left() + 14.0, rect.center().y), Vec2::splat(13.0)),
        icon,
        fg,
        1.6,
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
    p.card_frame()
        .inner_margin(14)
        .show_glass(ui, p, |ui| {
            // Width minus inner margin and outline, so a row of cards fits the computed width.
            ui.set_width(width - 28.0 - 2.0 * theme::OUTLINE);
            ui.set_height(84.0);
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(label).color(p.muted).font(theme::bold(11.5)));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
                        ui.painter().rect(r, CornerRadius::same(9), p.accent, Stroke::new(2.0, p.ink), egui::StrokeKind::Inside);
                        icons::paint(ui.painter(), r.shrink(7.0), icon, p.on_accent, 1.7);
                    });
                });
                ui.label(RichText::new(value).color(p.text).font(theme::bold(22.0)));
                ui.label(RichText::new(hint).color(p.muted).size(10.5));
            });
        });
}

fn quick_row(ui: &mut Ui, label: &str, path: &Path, icon: Icon, p: &Palette) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::click());
    if response.hovered() {
        ui.painter().rect(rect, CornerRadius::same(10), p.hover, Stroke::new(2.0, p.ink), egui::StrokeKind::Inside);
    }
    let dot = egui::pos2(rect.left() + 17.0, rect.center().y);
    ui.painter().circle(dot, 11.0, p.accent, Stroke::new(2.0, p.ink));
    icons::paint(
        ui.painter(),
        egui::Rect::from_center_size(dot, Vec2::splat(12.0)),
        icon,
        p.on_accent,
        1.6,
    );
    ui.painter().text(
        egui::pos2(rect.left() + 36.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        theme::bold(12.5),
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

/// One chip per running service: name, CPU % of the machine, memory of its process tree.
fn usage_card(ui: &mut Ui, rows: &[usage::Usage], p: &Palette) {
    let cpu: f32 = rows.iter().filter_map(|r| r.cpu).sum();
    let rss: u64 = rows.iter().map(|r| r.rss).sum();
    let pct = |c: Option<f32>| c.map_or(String::from("…"), |c| format!("{c:.1}%"));
    card(ui, p, |ui| {
        ui.set_width(ui.available_width());
        card_title(ui, "Resources", &format!("glint stack: {} CPU, {}", pct(Some(cpu)), usage::bytes(rss)), p);
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);
            for row in rows {
                Frame::new()
                    .fill(p.hover)
                    .stroke(Stroke::new(2.0, p.ink))
                    .corner_radius(10)
                    .inner_margin(Margin::symmetric(10, 5))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&row.name).color(p.text).font(theme::bold(12.0)));
                            ui.label(RichText::new(format!("{} · {}", pct(row.cpu), usage::bytes(row.rss))).color(p.muted).size(11.0));
                        });
                    });
            }
        })
        .response
        .on_hover_text("CPU is a share of the whole machine; memory counts each service with its child processes.");
    });
}

fn kv(ui: &mut Ui, label: &str, value: &str, p: &Palette) {
    ui.vertical(|ui| {
        ui.label(RichText::new(label).color(p.faint).size(10.0));
        ui.add(egui::Label::new(RichText::new(value).color(p.text).size(11.5)).truncate());
    });
}

fn empty_hint(ui: &mut Ui, _icon: Icon, title: &str, text: &str, p: &Palette) {
    Frame::new()
        .fill(p.hover)
        .stroke(Stroke::new(2.0, p.ink))
        .corner_radius(14)
        .inner_margin(18)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.vertical_centered(|ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(72.0), Sense::hover());
                theme::mascot(ui.painter(), r.center(), 72.0, p.ink);
                ui.add_space(4.0);
                ui.label(RichText::new(title).color(p.text).font(theme::bold(14.0)));
                ui.label(RichText::new(text).color(p.muted).size(11.0));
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

/// An explicit override from Settings, else glint's own active DBX; the system is not searched.
fn dbx_gui_path(configured: &str, env: &env::EnvState) -> Option<PathBuf> {
    if !configured.trim().is_empty() {
        let path = PathBuf::from(configured.trim());
        return path.is_file().then_some(path);
    }
    env.dbx_exe()
}

/// `extra` dirs go in front of PATH, so the terminal finds glint's PHP, Composer and MySQL first.
fn prepend_path(existing: &std::ffi::OsStr, extra: &[PathBuf]) -> std::ffi::OsString {
    let mut dirs: Vec<PathBuf> = extra.to_vec();
    dirs.extend(std::env::split_paths(existing));
    std::env::join_paths(dirs).unwrap_or_else(|_| existing.to_os_string())
}

/// `extra` goes in front of PATH; `envs` are set for the terminal session (`JAVA_HOME`, ...).
/// Linux and macOS terminals get both through a generated shell script (see `open_terminal`).
fn spawn_terminal(cwd: &Path, extra: &[PathBuf], envs: &[(&'static str, PathBuf)]) -> Result<(), String> {
    env::platform::open_terminal(cwd, extra, envs)
}

#[cfg(test)]
mod startup_tests {
    use super::*;

    #[test]
    fn pages_have_distinct_icons() {
        for (i, a) in Page::ALL.iter().enumerate() {
            for b in &Page::ALL[i + 1..] {
                assert_ne!(a.icon(), b.icon(), "{a:?} and {b:?}");
            }
        }
    }

    #[test]
    fn start_directory_selection() {
        struct TempDir(PathBuf);
        impl Drop for TempDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("glint-start-directory-{}-{stamp}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        let temp = TempDir(path);
        let folder = temp.0.join("workspace with spaces");
        std::fs::create_dir(&folder).unwrap();
        let file = temp.0.join("file");
        std::fs::write(&file, "not a directory").unwrap();
        let mut settings = Settings { start_dir: folder.clone(), ..Settings::default() };

        apply_start_dir(&mut settings, None).unwrap();
        assert_eq!(settings.start_dir, folder);
        apply_start_dir(&mut settings, Some(Path::new("."))).unwrap();
        assert_eq!(settings.start_dir, std::env::current_dir().unwrap());
        apply_start_dir(&mut settings, Some(&folder)).unwrap();
        let selected = folder.clone();
        assert_eq!(settings.start_dir, selected);
        assert!(!selected.display().to_string().starts_with(r"\\?\"));

        for invalid in [temp.0.join("missing"), file] {
            let error = apply_start_dir(&mut settings, Some(&invalid)).unwrap_err();
            assert!(error.contains("not an accessible directory"));
            assert!(error.contains(&invalid.display().to_string()));
            assert_eq!(settings.start_dir, selected);
        }
    }
}

/// Windows paths hold `:`; the Unix form is tested in `env::platform`.
#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn path_prepend() {
        let existing = std::env::join_paths([PathBuf::from(r"C:\Windows"), PathBuf::from(r"D:\x y")]).unwrap();
        let out = env::platform::prepend_path(&existing, &[PathBuf::from(r"D:\g\php-8.3"), PathBuf::from(r"D:\g\composer")]);
        let parts: Vec<PathBuf> = std::env::split_paths(&out).collect();
        assert_eq!(parts[0], PathBuf::from(r"D:\g\php-8.3"));
        assert_eq!(parts[1], PathBuf::from(r"D:\g\composer"));
        assert_eq!(parts[3], PathBuf::from(r"D:\x y"));
        assert_eq!(env::platform::prepend_path(&existing, &[]), existing);
    }
}
