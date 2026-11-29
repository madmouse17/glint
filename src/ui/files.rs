use std::fs;
use std::path::{Component, Path, PathBuf};

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, FontId, Frame, Key, Layout, Margin,
    Rect, Response, RichText, ScrollArea, Sense, Stroke, TextEdit, Ui, Vec2,
};

use crate::ui::config::{canonical_dir, home_dir, user_name, Settings, SortKey};
use crate::ui::icons::{self, Icon};
use crate::ui::theme::{alpha, Palette};

use crate::{acl_plus, err_text, format_time, human_size, mode_string};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    Dir,
    Symlink,
    Image,
    Video,
    Audio,
    Archive,
    Database,
    Document,
    Code,
    Other,
}

impl FileKind {
    fn icon(self) -> Icon {
        match self {
            Self::Dir => Icon::Folder,
            Self::Symlink => Icon::Link,
            Self::Image => Icon::Image,
            Self::Video => Icon::Video,
            Self::Audio => Icon::Audio,
            Self::Archive => Icon::Archive,
            Self::Database => Icon::Database,
            Self::Document => Icon::FileText,
            Self::Code => Icon::Code,
            Self::Other => Icon::File,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Dir => "Folder",
            Self::Symlink => "Symbolic link",
            Self::Image => "Image",
            Self::Video => "Video",
            Self::Audio => "Audio",
            Self::Archive => "Archive",
            Self::Database => "Database",
            Self::Document => "Document",
            Self::Code => "Source code",
            Self::Other => "File",
        }
    }
}

#[derive(Clone, Debug)]
pub struct FileItem {
    pub name: String,
    name_lower: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub target: Option<String>,
    pub len: u64,
    pub mtime: u64,
    pub when: String,
    pub mode: String,
    pub kind: FileKind,
}

impl FileItem {
    fn size_text(&self, human: bool) -> String {
        if self.is_dir {
            String::from("—")
        } else if human {
            human_size(self.len)
        } else {
            self.len.to_string()
        }
    }
}

pub struct FilesState {
    pub current: PathBuf,
    history: Vec<PathBuf>,
    hist_idx: usize,
    pub selected: Option<PathBuf>,
    pub error: Option<String>,
    pub search: String,
    pub items: Vec<FileItem>,
    requested_open: Option<PathBuf>,
    focus_search: bool,
    inspector: Option<FileItem>,
    notice: Option<(String, f64)>,
}

impl FilesState {
    pub fn new(start: Option<PathBuf>, settings: &Settings) -> Self {
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Some(dir) = start {
            candidates.push(dir);
        }
        if let Some(configured) = canonical_dir(&settings.start_dir) {
            candidates.push(configured);
        }
        candidates.push(home_dir());
        if let Ok(cwd) = std::env::current_dir() {
            candidates.push(cwd);
        }
        candidates.push(PathBuf::from(if cfg!(windows) { "C:\\" } else { "/" }));

        let current = candidates
            .into_iter()
            .find(|p| p.is_dir())
            .map(|p| fs::canonicalize(&p).unwrap_or(p))
            .unwrap_or_else(|| PathBuf::from("."));

        let mut state = Self {
            history: vec![current.clone()],
            current,
            hist_idx: 0,
            selected: None,
            error: None,
            search: String::new(),
            items: Vec::new(),
            requested_open: None,
            focus_search: false,
            inspector: None,
            notice: None,
        };
        state.reload(settings);
        state
    }

    pub fn take_open(&mut self) -> Option<PathBuf> {
        self.requested_open.take()
    }

    pub fn refresh(&mut self, settings: &Settings) {
        self.reload(settings);
    }

    pub fn navigate(&mut self, path: &Path, settings: &Settings) {
        let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if target == self.current {
            self.reload(settings);
            return;
        }
        match load_items(&target, settings.show_hidden) {
            Ok(items) => {
                self.history.truncate(self.hist_idx + 1);
                self.history.push(target.clone());
                self.hist_idx = self.history.len() - 1;
                self.current = target;
                self.items = items;
                self.selected = None;
                self.search.clear();
                self.error = None;
            }
            Err(e) => self.error = Some(e),
        }
    }

    pub fn go_back(&mut self, settings: &Settings) {
        if self.hist_idx == 0 {
            return;
        }
        self.go_to_history(self.hist_idx - 1, settings);
    }

    pub fn go_forward(&mut self, settings: &Settings) {
        if self.hist_idx + 1 >= self.history.len() {
            return;
        }
        self.go_to_history(self.hist_idx + 1, settings);
    }

    pub fn go_up(&mut self, settings: &Settings) {
        let parent = self.current.parent().map(Path::to_path_buf);
        if let Some(parent) = parent {
            if parent != self.current {
                self.navigate(&parent, settings);
            }
        }
    }

    fn go_to_history(&mut self, idx: usize, settings: &Settings) {
        let Some(path) = self.history.get(idx).cloned() else {
            return;
        };
        match load_items(&path, settings.show_hidden) {
            Ok(items) => {
                self.current = path;
                self.hist_idx = idx;
                self.items = items;
                self.selected = None;
                self.search.clear();
                self.error = None;
            }
            Err(e) => self.error = Some(e),
        }
    }

    fn reload(&mut self, settings: &Settings) {
        match load_items(&self.current, settings.show_hidden) {
            Ok(items) => {
                self.items = items;
                self.error = None;
                if let Some(selected) = &self.selected {
                    if !self.items.iter().any(|i| &i.path == selected) {
                        self.selected = None;
                    }
                }
            }
            Err(e) => {
                self.items.clear();
                self.error = Some(e);
            }
        }
        self.sort(settings);
    }

    fn toggle_sort(&mut self, key: SortKey, settings: &mut Settings) {
        if settings.sort == key {
            settings.ascending = !settings.ascending;
        } else {
            settings.sort = key;
            settings.ascending = !matches!(key, SortKey::Size | SortKey::Modified);
        }
        self.sort(settings);
    }

    fn sort(&mut self, settings: &Settings) {
        self.items.sort_by(|a, b| {
            if settings.dirs_first && a.is_dir != b.is_dir {
                return b.is_dir.cmp(&a.is_dir);
            }
            let ord = match settings.sort {
                SortKey::Name => a.name_lower.cmp(&b.name_lower).then(a.name.cmp(&b.name)),
                SortKey::Size => a.len.cmp(&b.len),
                SortKey::Modified => a.mtime.cmp(&b.mtime),
                SortKey::Mode => a.mode.cmp(&b.mode),
            };
            let ord = ord.then(a.name_lower.cmp(&b.name_lower));
            if settings.ascending {
                ord
            } else {
                ord.reverse()
            }
        });
    }

}

fn load_items(dir: &Path, show_hidden: bool) -> Result<Vec<FileItem>, String> {
    let read = fs::read_dir(dir).map_err(|e| format!("{}: {}", dir.display(), err_text(&e)))?;
    let mut items = Vec::new();
    for entry in read.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if !show_hidden && name.starts_with('.') {
            continue;
        }
        let Ok(smeta) = fs::symlink_metadata(&path) else {
            continue;
        };
        let is_symlink = smeta.file_type().is_symlink();
        let target_meta = if is_symlink { fs::metadata(&path).ok() } else { None };
        let is_dir = target_meta
            .as_ref()
            .map(|m| m.is_dir())
            .unwrap_or_else(|| smeta.is_dir());
        let target = if is_symlink {
            fs::read_link(&path).ok().map(|p| p.to_string_lossy().into_owned())
        } else {
            None
        };
        let len = if is_dir {
            0
        } else {
            target_meta.as_ref().map(|m| m.len()).unwrap_or_else(|| smeta.len())
        };
        let mtime = mtime_secs(&smeta);
        let extension = path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let kind = kind_from(&extension, is_dir, is_symlink, &smeta);
        let name_lower = name.to_lowercase();
        let mode = mode_string(&smeta, acl_plus(&path));
        items.push(FileItem {
            name,
            name_lower,
            path,
            is_dir,
            target,
            len,
            mtime,
            when: format_time(mtime),
            mode,
            kind,
        });
    }
    Ok(items)
}

fn mtime_secs(meta: &fs::Metadata) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        meta.mtime().max(0) as u64
    }
    #[cfg(not(unix))]
    {
        meta.modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }
}

fn kind_from(ext: &str, is_dir: bool, is_symlink: bool, meta: &fs::Metadata) -> FileKind {
    if is_symlink {
        return FileKind::Symlink;
    }
    if is_dir {
        return FileKind::Dir;
    }
    const IMAGE: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "bmp", "svg", "ico", "tif", "tiff", "avif", "heic"];
    const VIDEO: &[&str] = &["mp4", "mkv", "avi", "mov", "webm", "flv", "wmv", "m4v", "mpg", "mpeg"];
    const AUDIO: &[&str] = &["mp3", "flac", "wav", "ogg", "m4a", "aac", "opus", "wma", "mid", "midi"];
    const ARCHIVE: &[&str] = &["zip", "tar", "gz", "bz2", "xz", "zst", "7z", "rar", "lz4", "lzma", "tgz", "tbz2", "txz", "deb", "rpm", "apk", "jar"];
    const DATABASE: &[&str] = &["db", "sqlite", "sqlite3", "duckdb", "mdb", "accdb", "parquet"];
    const DOCUMENT: &[&str] = &["pdf", "txt", "md", "rst", "rtf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "odt", "ods", "odp", "csv", "epub"];
    const CODE: &[&str] = &["rs", "go", "c", "h", "cc", "cpp", "cxx", "hpp", "py", "js", "mjs", "ts", "tsx", "jsx", "java", "kt", "kts", "rb", "php", "sh", "bash", "zsh", "fish", "lua", "sql", "html", "htm", "css", "scss", "sass", "json", "jsonc", "toml", "yaml", "yml", "xml", "ini", "cfg", "conf", "lock", "gradle", "cmake", "nix", "swift", "dart", "cs", "fs", "vb", "pl", "ex", "exs", "erl", "hrl", "clj", "scala", "groovy", "asm", "s", "vue", "svelte"];
    if IMAGE.contains(&ext) {
        FileKind::Image
    } else if VIDEO.contains(&ext) {
        FileKind::Video
    } else if AUDIO.contains(&ext) {
        FileKind::Audio
    } else if ARCHIVE.contains(&ext) {
        FileKind::Archive
    } else if DATABASE.contains(&ext) {
        FileKind::Database
    } else if DOCUMENT.contains(&ext) {
        FileKind::Document
    } else if CODE.contains(&ext) {
        FileKind::Code
    } else {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if meta.permissions().mode() & 0o111 != 0 {
                return FileKind::Other;
            }
        }
        FileKind::Other
    }
}

fn visible_indices(items: &[FileItem], query: &str) -> Vec<usize> {
    let q = query.trim().to_lowercase();
    items
        .iter()
        .enumerate()
        .filter(|(_, item)| q.is_empty() || item.name_lower.contains(&q))
        .map(|(i, _)| i)
        .collect()
}

fn select_offset(state: &mut FilesState, delta: isize) {
    let visible = visible_indices(&state.items, &state.search);
    if visible.is_empty() {
        return;
    }
    let current = state
        .selected
        .as_ref()
        .and_then(|sel| visible.iter().position(|&i| &state.items[i].path == sel));
    let next = match current {
        Some(i) => (i as isize + delta).clamp(0, visible.len() as isize - 1) as usize,
        None if delta >= 0 => 0,
        None => visible.len() - 1,
    };
    state.selected = Some(state.items[visible[next]].path.clone());
}

#[derive(Default)]
struct ToolbarAction {
    back: bool,
    forward: bool,
    up: bool,
    refresh: bool,
    toggle_hidden: bool,
    sort: Option<SortKey>,
    goto: Option<PathBuf>,
}

impl FilesState {
    pub fn show(&mut self, ui: &mut Ui, settings: &mut Settings, p: &Palette) {
        self.handle_keys(ui, settings);

        let action = self.toolbar(ui, settings, p);

        if action.refresh {
            self.reload(settings);
        }
        if action.toggle_hidden {
            settings.show_hidden = !settings.show_hidden;
            self.reload(settings);
        }
        if let Some(key) = action.sort {
            self.toggle_sort(key, settings);
        }
        if action.back {
            self.go_back(settings);
        } else if action.forward {
            self.go_forward(settings);
        } else if action.up {
            self.go_up(settings);
        }
        if let Some(path) = action.goto {
            self.navigate(&path, settings);
        }

        if let Some(err) = self.error.clone() {
            ui.add_space(8.0);
            let mut dismiss = false;
            Frame::new()
                .fill(alpha(p.danger, 22))
                .stroke(Stroke::new(1.0, alpha(p.danger, 90)))
                .corner_radius(10)
                .inner_margin(Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        icons::paint(ui.painter(), Rect::from_min_size(ui.cursor().min, Vec2::splat(15.0)), Icon::Info, p.danger, 1.5);
                        ui.add_space(6.0);
                        ui.label(RichText::new(err).color(p.text).size(12.5));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if toolbar_button(ui, Icon::Close, true, p, "Dismiss").clicked() {
                                dismiss = true;
                            }
                        });
                    });
                });
            if dismiss {
                self.error = None;
            }
        }

        ui.add_space(10.0);
        let height = ui.available_height().max(120.0);
        let current = self.current.clone();
        let mut goto = None;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            ui.allocate_ui_with_layout(
                Vec2::new(190.0, height),
                Layout::top_down(Align::Min),
                |ui| {
                    goto = places(ui, &current, p);
                },
            );
            self.table(ui, settings, p, height);
        });
        if let Some(path) = goto {
            self.navigate(&path, settings);
        }

        self.inspector_window(ui, p);
        if let Some((text, until)) = self.notice.clone() {
            let now = ui.input(|i| i.time);
            if now < until {
                egui::Area::new(egui::Id::new("glint-toast"))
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
        self.tick_notice(ui);
    }

    fn toolbar(&mut self, ui: &mut Ui, settings: &Settings, p: &Palette) -> ToolbarAction {
        let mut action = ToolbarAction::default();
        Frame::new()
            .fill(p.card)
            .stroke(Stroke::new(1.0, p.border))
            .corner_radius(12)
            .inner_margin(10)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if toolbar_button(ui, Icon::ArrowLeft, self.hist_idx > 0, p, "Back  (Alt+Left)").clicked() {
                        action.back = true;
                    }
                    if toolbar_button(ui, Icon::ArrowRight, self.hist_idx + 1 < self.history.len(), p, "Forward  (Alt+Right)").clicked() {
                        action.forward = true;
                    }
                    if toolbar_button(ui, Icon::ArrowUp, self.current.parent().is_some(), p, "Up  (Backspace)").clicked() {
                        action.up = true;
                    }
                    if toolbar_button(ui, Icon::Refresh, true, p, "Refresh  (F5)").clicked() {
                        action.refresh = true;
                    }
                    ui.add_space(4.0);

                    let available = ui.available_width();
                    let search_w = if available > 520.0 { 184.0 } else { 140.0 };
                    let crumb_w = (available - search_w - 46.0 - 18.0).max(76.0);
                    action.goto = breadcrumb(ui, &self.current, crumb_w, p);

                    ui.add_space(2.0);
                    if toolbar_button(
                        ui,
                        if settings.show_hidden { Icon::Eye } else { Icon::EyeOff },
                        true,
                        p,
                        if settings.show_hidden { "Hide dotfiles  (Ctrl+H)" } else { "Show dotfiles  (Ctrl+H)" },
                    )
                    .clicked()
                    {
                        action.toggle_hidden = true;
                    }

                    let edit_w = (search_w - 48.0).max(48.0);
                    Frame::new()
                        .fill(p.field)
                        .stroke(Stroke::new(1.0, p.border))
                        .corner_radius(8)
                        .inner_margin(Margin::symmetric(8, 5))
                        .show(ui, |ui| {
                            ui.set_width(search_w);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 5.0;
                                let (r, _) = ui.allocate_exact_size(Vec2::splat(13.0), Sense::hover());
                                icons::paint(ui.painter(), r, Icon::Search, p.faint, 1.4);
                                let edit = ui.add(
                                    TextEdit::singleline(&mut self.search)
                                        .desired_width(edit_w)
                                        .frame(Frame::NONE)
                                        .hint_text("Filter files"),
                                );
                                if self.focus_search {
                                    edit.request_focus();
                                    self.focus_search = false;
                                }
                                if !self.search.is_empty()
                                    && small_button(ui, Icon::Close, p.faint, p, "Clear filter").clicked()
                                {
                                    self.search.clear();
                                }
                            });
                        });
                });
            });
        action
    }

    fn handle_keys(&mut self, ui: &Ui, settings: &mut Settings) {
        let ctx = ui.ctx();
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        let cmd = ctx.input(|i| i.modifiers.command);
        let alt = ctx.input(|i| i.modifiers.alt);
        if cmd && ctx.input(|i| i.key_pressed(Key::H)) {
            settings.show_hidden = !settings.show_hidden;
            self.reload(settings);
            return;
        }
        if cmd && ctx.input(|i| i.key_pressed(Key::F)) {
            self.focus_search = true;
            return;
        }
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.search.clear();
        }
        if alt && ctx.input(|i| i.key_pressed(Key::ArrowLeft)) {
            self.go_back(settings);
            return;
        }
        if alt && ctx.input(|i| i.key_pressed(Key::ArrowRight)) {
            self.go_forward(settings);
            return;
        }
        if ctx.input(|i| i.key_pressed(Key::F5)) {
            self.reload(settings);
            return;
        }
        if ctx.input(|i| i.key_pressed(Key::Backspace)) {
            self.go_up(settings);
            return;
        }
        if ctx.input(|i| i.key_pressed(Key::ArrowDown)) {
            select_offset(self, 1);
        }
        if ctx.input(|i| i.key_pressed(Key::ArrowUp)) {
            select_offset(self, -1);
        }
        if ctx.input(|i| i.key_pressed(Key::Enter)) {
            if let Some(path) = self.selected.clone() {
                if fs::metadata(&path).map(|m| m.is_dir()).unwrap_or(false) {
                    self.navigate(&path, settings);
                } else {
                    self.requested_open = Some(path);
                }
            }
        }
    }

    fn tick_notice(&mut self, ui: &Ui) {
        let now = ui.input(|i| i.time);
        if let Some((_, until)) = &self.notice {
            if now > *until {
                self.notice = None;
            }
        }
    }

    fn inspector_window(&mut self, ui: &Ui, p: &Palette) {
        let Some(item) = self.inspector.clone() else {
            return;
        };
        let mut open = true;
        let mut close = false;
        egui::Window::new(RichText::new("Properties").color(p.text).size(14.0))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(480.0)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ui.ctx(), |ui| {
                ui.set_width(460.0);
                egui::Grid::new("glint-props")
                    .num_columns(2)
                    .spacing([18.0, 8.0])
                    .show(ui, |ui| {
                        for (key, value) in properties(&item) {
                            ui.label(RichText::new(key).color(p.muted).size(12.0));
                            ui.label(RichText::new(value).color(p.text).size(12.0));
                            ui.end_row();
                        }
                    });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Copy path").clicked() {
                        ui.ctx().copy_text(item.path.display().to_string());
                        self.notice = Some(("Path copied".into(), ui.input(|i| i.time) + 2.0));
                    }
                    if ui.button("Close").clicked() {
                        close = true;
                    }
                });
            });
        if !open || close {
            self.inspector = None;
        }
    }
}

fn properties(item: &FileItem) -> Vec<(&'static str, String)> {
    vec![
        ("Name", item.name.clone()),
        ("Type", item.kind.label().to_string()),
        ("Path", item.path.display().to_string()),
        ("Size", if item.is_dir { String::from("—") } else { human_size(item.len) }),
        ("Modified", item.when.clone()),
        ("Permissions", item.mode.clone()),
        ("Target", item.target.clone().unwrap_or_else(|| String::from("—"))),
    ]
}

fn toolbar_button(ui: &mut Ui, icon: Icon, enabled: bool, p: &Palette, tip: &str) -> Response {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(28.0), sense);
    if enabled && response.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(7), p.hover);
    }
    let color = if enabled { p.muted } else { alpha(p.faint, 110) };
    icons::paint(ui.painter(), rect.shrink(7.0), icon, color, 1.5);
    response.on_hover_text(tip)
}

fn small_button(ui: &mut Ui, icon: Icon, color: Color32, p: &Palette, tip: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(4), p.hover);
    }
    icons::paint(ui.painter(), rect.shrink(2.5), icon, color, 1.3);
    response.on_hover_text(tip)
}

fn breadcrumb(ui: &mut Ui, current: &Path, width: f32, p: &Palette) -> Option<PathBuf> {
    let mut goto = None;
    let frame = Frame::new()
        .fill(p.field)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(8)
        .inner_margin(Margin::symmetric(8, 4));
    frame
        .show(ui, |ui| {
            ui.set_width(width.max(60.0));
            ui.set_height(20.0);
            ScrollArea::horizontal()
                .id_salt("glint-crumbs")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 1.0;
                        let crumbs = crumbs(current);
                        let last = crumbs.len().saturating_sub(1);
                        for (idx, (label, path)) in crumbs.into_iter().enumerate() {
                            if idx > 0 {
                                let (r, _) = ui.allocate_exact_size(Vec2::new(12.0, 18.0), Sense::hover());
                                icons::paint(ui.painter(), r, Icon::ChevronRight, p.faint, 1.2);
                            }
                            let color = if idx == last { p.text } else { p.muted };
                            let button = ui.add(
                                egui::Button::new(RichText::new(label).size(12.0).color(color))
                                    .frame(false)
                                    .min_size(Vec2::new(0.0, 18.0)),
                            );
                            if button.clicked() {
                                goto = Some(path);
                            }
                        }
                    });
                });
        })
        .response
        .on_hover_text(current.display().to_string());
    goto
}

fn crumbs(current: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let mut acc = PathBuf::new();
    for component in current.components() {
        acc.push(component.as_os_str());
        let label = match component {
            Component::RootDir => {
                if cfg!(windows) { "\\".to_string() } else { "/".to_string() }
            }
            Component::Prefix(prefix) => prefix.as_os_str().to_string_lossy().into_owned(),
            _ => component.as_os_str().to_string_lossy().into_owned(),
        };
        if label.is_empty() {
            continue;
        }
        out.push((label, acc.clone()));
    }
    if out.is_empty() {
        out.push((current.display().to_string(), current.to_path_buf()));
    }
    out
}

impl FilesState {
    fn table(&mut self, ui: &mut Ui, settings: &mut Settings, p: &Palette, height: f32) {
        const SIZE_W: f32 = 82.0;
        const TIME_W: f32 = 124.0;
        const MODE_W: f32 = 84.0;
        const GAP: f32 = 8.0;

        let visible = visible_indices(&self.items, &self.search);
        let row_h = settings.row_height.clamp(24.0, 48.0);
        let mut goto: Option<PathBuf> = None;
        let mut open: Option<PathBuf> = None;
        let mut inspect: Option<FileItem> = None;
        let mut selection = self.selected.clone();
        let mut copy: Option<String> = None;
        let mut sort_click: Option<SortKey> = None;
        let mut hidden_click = false;

        Frame::new()
            .fill(p.card)
            .stroke(Stroke::new(1.0, p.border))
            .corner_radius(12)
            .inner_margin(0)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_height(height);

                ui.with_layout(Layout::top_down(Align::Min), |ui| {

                let full_w = ui.available_width();
                let name_w = (full_w - 24.0 - SIZE_W - TIME_W - MODE_W - GAP * 3.0).max(120.0);
                Frame::new()
                    .fill(p.field)
                    .corner_radius(CornerRadius { nw: 12, ne: 12, sw: 0, se: 0 })
                    .inner_margin(Margin::symmetric(0, 0))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            ui.add_space(12.0);
                            if header_cell(ui, "Name", name_w, false, settings.sort == SortKey::Name, settings.ascending, p) {
                                sort_click = Some(SortKey::Name);
                            }
                            ui.add_space(GAP);
                            if header_cell(ui, "Size", SIZE_W, true, settings.sort == SortKey::Size, settings.ascending, p) {
                                sort_click = Some(SortKey::Size);
                            }
                            ui.add_space(GAP);
                            if header_cell(ui, "Modified", TIME_W, false, settings.sort == SortKey::Modified, settings.ascending, p) {
                                sort_click = Some(SortKey::Modified);
                            }
                            ui.add_space(GAP);
                            if header_cell(ui, "Mode", MODE_W, false, settings.sort == SortKey::Mode, settings.ascending, p) {
                                sort_click = Some(SortKey::Mode);
                            }
                        });
                    });
                ui.painter().hline(
                    ui.max_rect().x_range(),
                    ui.cursor().top(),
                    Stroke::new(1.0, p.border),
                );

                let list_h = (height - 78.0).max(60.0);
                if visible.is_empty() {
                    ui.add_space(6.0);
                    ui.vertical_centered(|ui| {
                        ui.add_space(list_h * 0.24);
                        let query = self.search.trim();
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::hover());
                        icons::paint(ui.painter(), r, if query.is_empty() { Icon::Folder } else { Icon::Search }, p.faint, 1.4);
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(if query.is_empty() {
                                "This folder is empty"
                            } else {
                                "No files match the filter"
                            })
                            .color(p.muted)
                            .size(12.5),
                        );
                        if !query.is_empty() {
                            if ui.link(RichText::new("Clear filter").color(p.accent).size(12.0)).clicked() {
                                hidden_click = true;
                            }
                        }
                    });
                } else {
                    ScrollArea::vertical()
                        .id_salt("glint-file-rows")
                        .auto_shrink([false, false])
                        .max_height(list_h)
                        .show_rows(ui, row_h, visible.len(), |ui, range| {
                            for slot in range {
                                let idx = visible[slot];
                                let item = &self.items[idx];
                                let is_selected = selection.as_deref() == Some(item.path.as_path());
                                let strip = slot % 2 == 1;
                                let (rect, response) = ui.allocate_exact_size(
                                    Vec2::new(ui.available_width(), row_h),
                                    Sense::click(),
                                );
                                let rect = rect.with_max_x(rect.right() - 1.0);
                                if is_selected {
                                    ui.painter().rect_filled(rect, CornerRadius::ZERO, alpha(p.accent, 42));
                                } else if response.hovered() {
                                    ui.painter().rect_filled(rect, CornerRadius::ZERO, p.hover);
                                } else if strip {
                                    ui.painter().rect_filled(rect, CornerRadius::ZERO, alpha(p.faint, 8));
                                }

                                let content_left = rect.left() + 12.0;
                                let content_right = ui.max_rect().right() - 12.0;
                                let mode_left = content_right - MODE_W;
                                let time_left = mode_left - GAP - TIME_W;
                                let size_right = time_left - GAP - 4.0;
                                let name_left = content_left + 30.0;

                                let icon_rect = Rect::from_center_size(
                                    egui::Pos2::new(content_left + 9.0, rect.center().y),
                                    Vec2::splat(17.0),
                                );
                                let glyph = item.kind.icon();
                                let color = if item.is_dir { p.accent } else { kind_color(item.kind, p) };
                                icons::paint(ui.painter(), icon_rect, glyph, color, 1.4);

                                let painter = ui.painter();
                                let clip = painter.with_clip_rect(rect);
                                clip.text(
                                    egui::Pos2::new(name_left, rect.center().y),
                                    Align2::LEFT_CENTER,
                                    &item.name,
                                    FontId::proportional(13.0),
                                    if item.is_dir { p.text } else { p.text },
                                );
                                let size_text = item.size_text(settings.human);
                                painter.text(
                                    egui::Pos2::new(size_right, rect.center().y),
                                    Align2::RIGHT_CENTER,
                                    size_text,
                                    FontId::monospace(11.5),
                                    p.muted,
                                );
                                painter.with_clip_rect(Rect::from_min_max(
                                    egui::Pos2::new(time_left, rect.top()),
                                    egui::Pos2::new(time_left + TIME_W, rect.bottom()),
                                )).text(
                                    egui::Pos2::new(time_left, rect.center().y),
                                    Align2::LEFT_CENTER,
                                    &item.when,
                                    FontId::proportional(11.5),
                                    p.muted,
                                );
                                painter.with_clip_rect(Rect::from_min_max(
                                    egui::Pos2::new(mode_left, rect.top()),
                                    egui::Pos2::new(mode_left + MODE_W, rect.bottom()),
                                )).text(
                                    egui::Pos2::new(mode_left, rect.center().y),
                                    Align2::LEFT_CENTER,
                                    &item.mode,
                                    FontId::monospace(11.0),
                                    p.faint,
                                );
                                let response = response
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .on_hover_text(&item.name);
                                if response.clicked() {
                                    selection = Some(item.path.clone());
                                }
                                if response.double_clicked() {
                                    selection = Some(item.path.clone());
                                    if item.is_dir {
                                        goto = Some(item.path.clone());
                                    } else {
                                        open = Some(item.path.clone());
                                    }
                                }
                                response.context_menu(|ui| {
                                    ui.set_min_width(176.0);
                                    if ui.button("Open").clicked() {
                                        selection = Some(item.path.clone());
                                        if item.is_dir {
                                            goto = Some(item.path.clone());
                                        } else {
                                            open = Some(item.path.clone());
                                        }
                                        ui.close();
                                    }
                                    if ui.button("Copy path").clicked() {
                                        copy = Some(item.path.display().to_string());
                                        ui.close();
                                    }
                                    if ui.button("Copy name").clicked() {
                                        copy = Some(item.name.clone());
                                        ui.close();
                                    }
                                    ui.separator();
                                    if ui.button("Properties").clicked() {
                                        inspect = Some(item.clone());
                                        ui.close();
                                    }
                                });
                            }
                        });
                }

                ui.painter().hline(
                    ui.max_rect().x_range(),
                    ui.cursor().top(),
                    Stroke::new(1.0, p.border),
                );
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    let dirs = self.items.iter().filter(|i| i.is_dir).count();
                    let files = self.items.len().saturating_sub(dirs);
                    ui.label(
                        RichText::new(format!("{dirs} folders · {files} files"))
                            .color(p.faint)
                            .size(11.5),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(12.0);
                        if let Some(sel) = selection.as_ref().and_then(|s| self.items.iter().find(|i| &i.path == s)) {
                            let extra = if sel.is_dir {
                                String::from("folder")
                            } else {
                                human_size(sel.len)
                            };
                            ui.label(
                                RichText::new(format!("{} · {}", sel.name, extra))
                                    .color(p.muted)
                                    .size(11.5),
                            );
                        } else if !self.search.trim().is_empty() {
                            ui.label(
                                RichText::new(format!("{} of {} shown", visible.len(), self.items.len()))
                                    .color(p.accent)
                                    .size(11.5),
                            );
                        }
                    });
                });
                });
            });

        self.selected = selection;
        if hidden_click {
            self.search.clear();
        }
        if let Some(text) = copy {
            ui.ctx().copy_text(text);
            self.notice = Some(("Copied to clipboard".into(), ui.input(|i| i.time) + 2.0));
        }
        if let Some(item) = inspect {
            self.inspector = Some(item);
        }
        if let Some(key) = sort_click {
            self.toggle_sort(key, settings);
        }
        if let Some(path) = goto {
            self.navigate(&path, settings);
        }
        if let Some(path) = open {
            self.requested_open = Some(path);
        }
    }
}

fn kind_color(kind: FileKind, p: &Palette) -> Color32 {
    match kind {
        FileKind::Dir => p.accent,
        FileKind::Symlink => p.accent,
        FileKind::Image => p.accent,
        FileKind::Video => p.warning,
        FileKind::Audio => p.accent,
        FileKind::Archive => p.warning,
        FileKind::Database => p.accent,
        FileKind::Document => p.success,
        FileKind::Code => p.accent,
        FileKind::Other => p.muted,
    }
}

fn header_cell(
    ui: &mut Ui,
    label: &str,
    width: f32,
    right: bool,
    active: bool,
    ascending: bool,
    p: &Palette,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 30.0), Sense::click());
    let color = if active { p.accent } else { p.muted };
    if active {
        ui.painter().rect_filled(rect.shrink2(Vec2::new(2.0, 4.0)), CornerRadius::same(5), alpha(p.accent, 18));
    }
    let text_pos = if right {
        egui::Pos2::new(rect.right() - 4.0, rect.center().y)
    } else {
        egui::Pos2::new(rect.left() + 4.0, rect.center().y)
    };
    let align = if right { Align2::RIGHT_CENTER } else { Align2::LEFT_CENTER };
    ui.painter().text(text_pos, align, label, FontId::proportional(11.5), color);
    if active {
        let icon = if ascending { Icon::SortAsc } else { Icon::SortDesc };
        let icon_rect = Rect::from_center_size(
            egui::Pos2::new(rect.right() - 8.0, rect.center().y),
            Vec2::splat(11.0),
        );
        icons::paint(ui.painter(), icon_rect, icon, color, 1.2);
    }
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(format!("Sort by {label}"))
        .clicked()
}

fn places(ui: &mut Ui, current: &Path, p: &Palette) -> Option<PathBuf> {
    let mut goto = None;
    Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(12)
        .inner_margin(Margin::symmetric(10, 12))
        .show(ui, |ui| {
            ui.set_width(190.0);
            ui.label(RichText::new("PLACES").color(p.faint).size(10.5).strong());
            ui.add_space(4.0);
            let home = home_dir();
            let mut entries: Vec<(&str, Icon, PathBuf)> = Vec::new();
            {
                entries.push(("Home", Icon::Home, home.clone()));
                for (label, icon, rel) in [
                    ("Downloads", Icon::Download, "Downloads"),
                    ("Desktop", Icon::Desktop, "Desktop"),
                    ("Documents", Icon::Documents, "Documents"),
                    ("Pictures", Icon::Pictures, "Pictures"),
                    ("Music", Icon::Music, "Music"),
                    ("Videos", Icon::Movies, "Videos"),
                ] {
                    let path = home.join(rel);
                    if path.is_dir() {
                        entries.push((label, icon, path));
                    }
                }
            }
            for (label, icon, path) in entries {
                if place_row(ui, label, icon, &path, current, p) {
                    goto = Some(path);
                }
            }
            ui.add_space(6.0);
            let root = PathBuf::from(if cfg!(windows) { "C:\\" } else { "/" });
            if place_row(ui, if cfg!(windows) { "System drive" } else { "Root" }, Icon::HardDrive, &root, current, p) {
                goto = Some(root);
            }
            ui.add_space(10.0);
            ui.separator();
            ui.add_space(6.0);
            let user = user_name();
            ui.label(RichText::new(format!("Signed in as {user}")).color(p.faint).size(10.5));
        });
    goto
}

fn place_row(ui: &mut Ui, label: &str, icon: Icon, path: &Path, current: &Path, p: &Palette) -> bool {
    let active = current == path;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 28.0), Sense::click());
    if active {
        ui.painter().rect_filled(rect, CornerRadius::same(6), alpha(p.accent, 32));
    } else if response.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(6), p.hover);
    }
    let icon_rect = Rect::from_center_size(egui::Pos2::new(rect.left() + 14.0, rect.center().y), Vec2::splat(14.0));
    icons::paint(ui.painter(), icon_rect, icon, if active { p.accent } else { p.muted }, 1.3);
    ui.painter().text(
        egui::Pos2::new(rect.left() + 28.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(12.0),
        if active { p.text } else { p.muted },
    );
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(path.display().to_string())
        .clicked()
}

// __FILES_UI_END__


