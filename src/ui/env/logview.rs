//! Stack > Logs: glint's service logs and, per site, the framework logs (Laravel
//! `storage/logs/*.log`, CodeIgniter 4 `writable/logs/*.log`, CodeIgniter 3
//! `application/logs/*.php`). Laravel and CodeIgniter entries are parsed (time, level,
//! message, stack trace folded); level filter, search across all of a site's files, live
//! follow. Only the last 2 MB of a file is read. Nothing is deleted except by "Truncate log"
//! after a confirmation.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

use eframe::egui::{self, RichText, Ui};

use super::super::icons::{self, Icon};
use super::super::theme::{self, Palette};
use super::super::{action_button, badge, card, card_title, ghost_button, open_path};
use super::{framework, siteprocs, EnvState};

/// Bytes read from the end of a log.
pub const WINDOW: u64 = 2 * 1024 * 1024;
/// Entries drawn at most; the newest win.
const SHOWN: usize = 400;

/// The last `max` bytes of a file as text, starting at a line boundary.
pub fn tail_text(path: &Path, max: u64) -> String {
    read_from(path, 0, max).0
}

/// Text after byte `from`, at most the last `max` bytes, cut to a line start; plus the length.
fn read_from(path: &Path, from: u64, max: u64) -> (String, u64) {
    let Ok(mut file) = fs::File::open(path) else { return (String::new(), 0) };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let start = len.saturating_sub(max).max(from.min(len));
    let mut buf = Vec::new();
    if file.seek(SeekFrom::Start(start)).is_err() || file.take(max).read_to_end(&mut buf).is_err() {
        return (String::new(), len);
    }
    let text = String::from_utf8_lossy(&buf).replace("\r\n", "\n");
    let text = match (start > from && start > 0, text.find('\n')) {
        (true, Some(i)) => text[i + 1..].to_string(),
        _ => text,
    };
    (text, len)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Debug,
    Info,
    Notice,
    Warning,
    Error,
    Critical,
}

impl Level {
    pub fn parse(word: &str) -> Self {
        match word.to_ascii_lowercase().as_str() {
            "debug" => Self::Debug,
            "notice" => Self::Notice,
            "warning" | "warn" => Self::Warning,
            "error" | "err" => Self::Error,
            "critical" | "crit" | "alert" | "emergency" | "emerg" => Self::Critical,
            _ => Self::Info,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Debug => "DEBUG",
            Self::Info => "INFO",
            Self::Notice => "NOTICE",
            Self::Warning => "WARNING",
            Self::Error => "ERROR",
            Self::Critical => "CRITICAL",
        }
    }

    const FILTERS: [(Option<Self>, &'static str); 5] =
        [(None, "All levels"), (Some(Self::Info), "Info and up"), (Some(Self::Warning), "Warnings and up"), (Some(Self::Error), "Errors and up"), (Some(Self::Critical), "Critical only")];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Laravel,
    CodeIgniter,
    Plain,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub time: String,
    pub level: Level,
    /// Laravel's environment (`local`, `production`).
    pub env: String,
    pub message: String,
    pub trace: Vec<String>,
    /// The file it came from (for merged views).
    pub file: String,
}

fn is_datetime(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 19
        && b[..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'-'
        && b[7] == b'-'
        && (b[10] == b' ' || b[10] == b'T')
        && b[13] == b':'
        && b[16] == b':'
}

/// `[2026-12-01 10:00:00] local.ERROR: message` (also ISO times with offsets).
pub fn laravel_head(line: &str) -> Option<(String, String, Level, String)> {
    let rest = line.strip_prefix('[')?;
    let (time, rest) = rest.split_once("] ")?;
    if !is_datetime(time) {
        return None;
    }
    let (head, message) = match rest.split_once(": ") {
        Some(pair) => pair,
        None => (rest.strip_suffix(':')?, ""),
    };
    let (env, level) = head.rsplit_once('.')?;
    if env.is_empty() || env.contains(' ') || level.is_empty() || !level.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    Some((time.to_string(), env.to_string(), Level::parse(level), message.to_string()))
}

/// `ERROR - 2026-12-01 10:00:00 --> message` (CodeIgniter 3 and 4).
pub fn ci_head(line: &str) -> Option<(String, Level, String)> {
    let (level, rest) = line.split_once(" - ")?;
    if level.is_empty() || !level.bytes().all(|b| b.is_ascii_uppercase()) {
        return None;
    }
    let (time, message) = rest.split_once(" --> ")?;
    is_datetime(time).then(|| (time.to_string(), Level::parse(level), message.to_string()))
}

fn plain_level(line: &str) -> Level {
    let lower = line.to_ascii_lowercase();
    if ["emerg", "alert", "crit", "fatal"].iter().any(|w| lower.contains(w)) {
        Level::Critical
    } else if lower.contains("error") {
        Level::Error
    } else if lower.contains("warn") {
        Level::Warning
    } else if lower.contains("notice") {
        Level::Notice
    } else if lower.contains("debug") {
        Level::Debug
    } else {
        Level::Info
    }
}

/// Entries of a log text. Lines that do not start an entry belong to the one before (its
/// stack trace); lines before the first entry form an entry of their own.
pub fn parse(text: &str, format: Format, file: &str) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    for line in text.lines() {
        let head = match format {
            Format::Laravel => laravel_head(line).map(|(time, env, level, message)| Entry { time, level, env, message, trace: Vec::new(), file: file.to_string() }),
            Format::CodeIgniter => {
                if line.starts_with("<?php") && out.is_empty() {
                    continue;
                }
                ci_head(line).map(|(time, level, message)| Entry { time, level, env: String::new(), message, trace: Vec::new(), file: file.to_string() })
            }
            Format::Plain => {
                let folded = line.starts_with([' ', '\t', '#']) || line.starts_with("Stack trace") || line.starts_with("PHP  ");
                (!folded || out.is_empty()).then(|| Entry { time: String::new(), level: plain_level(line), env: String::new(), message: line.to_string(), trace: Vec::new(), file: file.to_string() })
            }
        };
        match (head, out.last_mut()) {
            (Some(entry), _) => out.push(entry),
            (None, Some(last)) => last.trace.push(line.to_string()),
            (None, None) => {
                if !line.trim().is_empty() {
                    out.push(Entry { time: String::new(), level: plain_level(line), env: String::new(), message: line.to_string(), trace: Vec::new(), file: file.to_string() });
                }
            }
        }
    }
    for entry in &mut out {
        while entry.trace.last().is_some_and(|l| l.trim().is_empty()) {
            entry.trace.pop();
        }
    }
    out
}

#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub label: String,
    pub path: PathBuf,
    pub format: Format,
}

/// A site's framework logs, newest file first.
pub fn site_sources(project: &Path) -> Vec<Source> {
    let mut out = Vec::new();
    for (dir, ext, format) in [("storage/logs", "log", Format::Laravel), ("writable/logs", "log", Format::CodeIgniter), ("application/logs", "php", Format::CodeIgniter)] {
        let mut files: Vec<(std::time::SystemTime, PathBuf)> = fs::read_dir(project.join(dir))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some(ext) && p.file_name().is_some_and(|n| n != "index.php"))
            .map(|p| (fs::metadata(&p).and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH), p))
            .collect();
        files.sort_by(|a, b| b.0.cmp(&a.0));
        out.extend(files.into_iter().map(|(_, path)| Source { label: format!("{dir}/{}", path.file_name().unwrap_or_default().to_string_lossy()), path, format }));
    }
    out
}

fn dir_logs(dir: &Path, prefix: &str) -> Vec<Source> {
    let mut out: Vec<Source> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("log"))
        .map(|path| Source { label: format!("{prefix}{}", path.file_name().unwrap_or_default().to_string_lossy()), path, format: Format::Plain })
        .collect();
    out.sort_by(|a, b| a.label.cmp(&b.label));
    out
}

#[derive(Clone, Debug, PartialEq)]
enum Sel {
    File(Source),
    /// Every framework log of one site, merged by time.
    Site(String),
}

#[derive(Default)]
pub struct LogView {
    sel: Option<Sel>,
    entries: Vec<Entry>,
    /// (file, length when read) of the files behind `entries`.
    seen: Vec<(PathBuf, u64)>,
    /// "Clear view": entries before this byte are hidden, per file.
    from: HashMap<PathBuf, u64>,
    level: Option<Level>,
    search: String,
    follow: bool,
    polled: f64,
    confirm_truncate: bool,
    message: Option<(bool, String)>,
    /// Traces the user opened, by entry identity so a reload (Follow) keeps them open.
    open: HashSet<String>,
    /// `entry_keys(&entries)`, kept with them.
    keys: Vec<String>,
    /// The list of logs on the left is folded away; the entries get the whole width.
    sources_hidden: bool,
}

/// Stable across reloads: the same entry gets the same key when the file grows.
/// The same entry repeated (same second, same message) gets its occurrence number.
fn entry_keys(entries: &[Entry]) -> Vec<String> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    entries
        .iter()
        .map(|e| {
            let base = format!("{}|{}|{}", e.file, e.time, e.message);
            let n = seen.entry(base.clone()).or_insert(0);
            *n += 1;
            format!("{base}|{n}")
        })
        .collect()
}

/// Height left in the visible page below the cursor (the page itself scrolls).
/// A square button with only an icon; `tip` says what it does.
pub(super) fn icon_button(ui: &mut Ui, icon: Icon, tip: &str, p: &Palette) -> egui::Response {
    let size = egui::vec2(30.0, 30.0);
    let (slot, response) = ui.allocate_exact_size(size + egui::Vec2::splat(theme::DEPTH), egui::Sense::click());
    let hovered = response.hovered();
    let rect = theme::block(ui.painter(), egui::Rect::from_min_size(slot.min, size), 10, if hovered { p.hover } else { p.card }, p, hovered, response.is_pointer_button_down_on());
    icons::paint(ui.painter(), rect.shrink(8.0), icon, p.text, 1.7);
    response.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub(super) fn rest_height(ui: &Ui) -> f32 {
    (ui.clip_rect().bottom() - ui.cursor().top() - 40.0).max(240.0)
}

impl LogView {
    /// Follow is on from the start: a new entry shows up without a click.
    pub fn new() -> Self {
        Self { follow: true, ..Self::default() }
    }

    fn files(&self, sources: &[Source]) -> Vec<Source> {
        match &self.sel {
            Some(Sel::File(src)) => vec![src.clone()],
            Some(Sel::Site(_)) => sources.to_vec(),
            None => Vec::new(),
        }
    }

    /// Reads (again) every file behind the view; only the last `WINDOW` bytes of each.
    pub fn load(&mut self, files: &[Source]) {
        let mut entries = Vec::new();
        let mut seen = Vec::new();
        for src in files {
            let from = self.from.get(&src.path).copied().unwrap_or(0);
            let (text, len) = read_from(&src.path, from, WINDOW);
            entries.extend(parse(&text, src.format, &src.label));
            seen.push((src.path.clone(), len));
        }
        if files.len() > 1 {
            entries.sort_by(|a, b| a.time.cmp(&b.time));
        }
        self.keys = entry_keys(&entries);
        self.entries = entries;
        self.seen = seen;
    }

    #[cfg(test)]
    pub(super) fn select_file(&mut self, src: Source) {
        self.load(std::slice::from_ref(&src));
        self.sel = Some(Sel::File(src));
        if let Some(key) = self.keys.first() {
            self.open.insert(key.clone());
        }
    }

    fn changed(&self) -> bool {
        self.seen.iter().any(|(path, len)| fs::metadata(path).map(|m| m.len()).unwrap_or(0) != *len)
    }

    fn visible(&self) -> Vec<(usize, &Entry)> {
        let needle = self.search.trim().to_lowercase();
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, e)| self.level.is_none_or(|min| e.level >= min))
            .filter(|(_, e)| {
                needle.is_empty() || e.message.to_lowercase().contains(&needle) || e.trace.iter().any(|l| l.to_lowercase().contains(&needle))
            })
            .collect()
    }
}

/// What the page shows when nothing is picked yet: the first site's log (all of them when it
/// has several), else glint's first.
fn first_pick(sites: &[(String, Vec<Source>)], glint: &[Source]) -> Option<Sel> {
    sites
        .iter()
        .find(|(_, files)| !files.is_empty())
        .map(|(host, files)| if files.len() == 1 { Sel::File(files[0].clone()) } else { Sel::Site(host.clone()) })
        .or_else(|| glint.first().map(|src| Sel::File(src.clone())))
}

impl EnvState {
    /// glint's own logs, then every site with its framework logs.
    pub(super) fn log_sources(&self) -> (Vec<Source>, Vec<(String, Vec<Source>)>) {
        let mut glint = dir_logs(&self.paths.logs(), "");
        glint.extend(dir_logs(&siteprocs::pid_dir(&self.paths), "site process: "));
        let sites = self.sites.iter().map(|s| (s.host.clone(), site_sources(&framework::project_dir(&s.root)))).collect();
        (glint, sites)
    }

    pub fn show_logs(&mut self, ui: &mut Ui, p: &Palette) {
        let (glint, sites) = self.log_sources();
        let mut pick: Option<Sel> = None;
        let lv = &mut self.logs_view;
        if lv.sel.is_none() {
            pick = first_pick(&sites, &glint);
        }
        let height = rest_height(ui);
        ui.horizontal_top(|ui| {
            if lv.sources_hidden && icon_button(ui, Icon::ArrowRight, "Show the list of logs", p).clicked() {
                lv.sources_hidden = false;
            }
            if !lv.sources_hidden {
            ui.allocate_ui_with_layout(egui::vec2(260.0, height), egui::Layout::top_down(egui::Align::Min), |ui| {
                card(ui, p, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Sources").color(p.text).font(theme::bold(12.5)));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if icon_button(ui, Icon::ArrowLeft, "Hide the list of logs", p).clicked() {
                                lv.sources_hidden = true;
                            }
                        });
                    });
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical().id_salt("log-sources").max_height(rest_height(ui)).auto_shrink([false, true]).show(ui, |ui| {
                    for (host, files) in sites.iter().filter(|(_, f)| !f.is_empty()) {
                        ui.label(RichText::new(host).color(p.text).font(super::super::theme::bold(12.0)));
                        {
                            let sel = Sel::Site(host.clone());
                            // One file: "all of them" would be the same list twice.
                            if files.len() > 1 && ui.selectable_label(lv.sel.as_ref() == Some(&sel), RichText::new(format!("All {} files, by time", files.len())).size(11.0)).clicked() {
                                pick = Some(sel);
                            }
                            for src in files {
                                let sel = Sel::File(src.clone());
                                if ui.selectable_label(lv.sel.as_ref() == Some(&sel), RichText::new(&src.label).size(11.0)).clicked() {
                                    pick = Some(sel);
                                }
                            }
                        }
                        ui.add_space(6.0);
                    }
                    let quiet = sites.iter().filter(|(_, f)| f.is_empty()).count();
                    if quiet > 0 {
                        ui.label(RichText::new(format!("{quiet} site(s) without framework logs")).color(p.faint).size(10.5));
                        ui.add_space(6.0);
                    }
                    ui.label(RichText::new("glint services").color(p.text).font(super::super::theme::bold(12.0)));
                    if glint.is_empty() {
                        ui.label(RichText::new("no logs yet").color(p.faint).size(10.5));
                    }
                    for src in &glint {
                        let sel = Sel::File(src.clone());
                        if ui.selectable_label(lv.sel.as_ref() == Some(&sel), RichText::new(&src.label).size(11.0).color(p.muted)).clicked() {
                            pick = Some(sel);
                        }
                    }
                    });
                });
            });
            }
            ui.vertical(|ui| {
                card(ui, p, |ui| {
                    // The card's raised edge sits outside its rect: keep it inside the page.
                    ui.set_width(ui.available_width() - theme::DEPTH);
                    let current: Vec<Source> = match &lv.sel {
                        Some(Sel::Site(host)) => sites.iter().find(|(h, _)| h == host).map(|(_, f)| f.clone()).unwrap_or_default(),
                        _ => Vec::new(),
                    };
                    let files = lv.files(&current);
                    if files.is_empty() {
                        card_title(ui, "Logs", "Pick a log on the left. Site logs are parsed; glint's own logs are shown line by line.", p);
                        return;
                    }
                    let title = match &lv.sel {
                        Some(Sel::Site(host)) => format!("{host}: all framework logs"),
                        Some(Sel::File(src)) => src.label.clone(),
                        None => String::new(),
                    };
                    card_title(ui, &title, &files.iter().map(|f| f.path.display().to_string()).collect::<Vec<_>>().join(", "), p);
                    ui.add_space(6.0);
                    let mut reload = false;
                    ui.horizontal_wrapped(|ui| {
                        let label = Level::FILTERS.iter().find(|(l, _)| *l == lv.level).map(|(_, t)| *t).unwrap_or("All levels");
                        egui::ComboBox::from_id_salt("log-level").selected_text(label).show_ui(ui, |ui| {
                            for (level, text) in Level::FILTERS {
                                ui.selectable_value(&mut lv.level, level, text);
                            }
                        });
                        ui.add(egui::TextEdit::singleline(&mut lv.search).margin(egui::Margin::symmetric(8, 5)).desired_width(200.0).hint_text("Search"));
                        ui.checkbox(&mut lv.follow, "Follow");
                        if ghost_button(ui, "Refresh", Icon::Refresh, p).clicked() {
                            reload = true;
                        }
                        if ghost_button(ui, "Clear view", Icon::Close, p).on_hover_text("Hides what is there now; the file is not changed").clicked() {
                            for (path, len) in &lv.seen {
                                lv.from.insert(path.clone(), *len);
                            }
                            reload = true;
                        }
                        if let Some(Sel::File(src)) = &lv.sel {
                            if ghost_button(ui, "Open file", Icon::External, p).clicked() {
                                if let Err(e) = open_path(&src.path) {
                                    lv.message = Some((false, e));
                                }
                            }
                            if !lv.confirm_truncate && ghost_button(ui, "Truncate log…", Icon::Trash, p).clicked() {
                                lv.confirm_truncate = true;
                            }
                        }
                    });
                    if lv.confirm_truncate {
                        if let Some(Sel::File(src)) = lv.sel.clone() {
                            ui.horizontal(|ui| {
                                badge(ui, "Confirm", p.danger_fill, p);
                                ui.label(RichText::new(format!("Empty {}? Its content is gone for good.", src.path.display())).color(p.text).size(11.0));
                                if action_button(ui, "Truncate", Icon::Trash, true, p, true).clicked() {
                                    lv.message = Some(match fs::OpenOptions::new().write(true).open(&src.path).and_then(|f| f.set_len(0)) {
                                        Ok(()) => (true, format!("{} truncated", src.label)),
                                        Err(e) => (false, format!("Could not truncate {}: {e}", src.path.display())),
                                    });
                                    lv.from.remove(&src.path);
                                    lv.confirm_truncate = false;
                                    reload = true;
                                }
                                if ghost_button(ui, "Cancel", Icon::Close, p).clicked() {
                                    lv.confirm_truncate = false;
                                }
                            });
                        }
                    }
                    if let Some((ok, text)) = &lv.message {
                        ui.label(RichText::new(text).color(if *ok { p.success } else { p.danger }).size(11.0));
                    }
                    let now = ui.input(|i| i.time);
                    if lv.follow {
                        if now - lv.polled >= 1.0 {
                            lv.polled = now;
                            reload |= lv.changed();
                        }
                        ui.ctx().request_repaint_after(Duration::from_secs(1));
                    }
                    if reload {
                        lv.load(&files);
                    }
                    let visible = lv.visible();
                    let total = visible.len();
                    ui.label(
                        RichText::new(if total > SHOWN { format!("{total} matching entries; the newest {SHOWN} are shown") } else { format!("{total} matching entries (last 2 MB of each file)") })
                            .color(p.faint)
                            .size(10.5),
                    );
                    ui.add_space(4.0);
                    let multi = files.len() > 1;
                    let mut toggles = Vec::new();
                    egui::ScrollArea::vertical().id_salt("log-entries").max_height(rest_height(ui)).stick_to_bottom(lv.follow).auto_shrink([false, true]).show(ui, |ui| {
                        for (i, e) in visible.iter().skip(total.saturating_sub(SHOWN)) {
                            let fill = match e.level {
                                Level::Critical | Level::Error => p.danger_fill,
                                Level::Warning => p.warning_fill,
                                Level::Notice | Level::Info => p.idle_fill,
                                Level::Debug => p.idle_fill,
                            };
                            ui.horizontal_top(|ui| {
                                ui.allocate_ui(egui::vec2(84.0, 22.0), |ui| badge(ui, e.level.label(), fill, p));
                                ui.vertical(|ui| {
                                    let mut meta = e.time.clone();
                                    if !e.env.is_empty() {
                                        meta.push_str(&format!("  {}", e.env));
                                    }
                                    if multi {
                                        meta.push_str(&format!("  {}", e.file));
                                    }
                                    if !meta.trim().is_empty() {
                                        ui.label(RichText::new(meta.trim()).color(p.faint).size(10.0));
                                    }
                                    ui.add(egui::Label::new(RichText::new(&e.message).color(p.text).font(egui::FontId::monospace(11.0))).wrap());
                                    if !e.trace.is_empty() {
                                        let open = lv.open.contains(&lv.keys[*i]);
                                        let text = if open { format!("Hide trace ({} lines)", e.trace.len()) } else { format!("Show trace ({} lines)", e.trace.len()) };
                                        if ui.link(RichText::new(text).size(10.5)).clicked() {
                                            toggles.push(lv.keys[*i].clone());
                                        }
                                        if open {
                                            ui.add(egui::Label::new(RichText::new(e.trace.join("\n")).color(p.muted).font(egui::FontId::monospace(10.5))).wrap());
                                        }
                                    }
                                });
                            });
                            ui.add_space(4.0);
                        }
                    });
                    for key in toggles {
                        if !lv.open.remove(&key) {
                            lv.open.insert(key);
                        }
                    }
                });
            });
        });
        if let Some(sel) = pick {
            let lv = &mut self.logs_view;
            lv.sel = Some(sel);
            lv.confirm_truncate = false;
            lv.message = None;
            lv.open.clear();
            let current: Vec<Source> = match &lv.sel {
                Some(Sel::Site(host)) => sites.iter().find(|(h, _)| h == host).map(|(_, f)| f.clone()).unwrap_or_default(),
                _ => Vec::new(),
            };
            let files = lv.files(&current);
            lv.load(&files);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_opens_on_the_first_log() {
        let src = |label: &str| Source { label: label.to_string(), path: PathBuf::from(label), format: Format::Plain };
        let quiet = (String::from("quiet.test"), Vec::new());
        let one = (String::from("one.test"), vec![src("laravel.log")]);
        let two = (String::from("two.test"), vec![src("a.log"), src("b.log")]);
        assert_eq!(first_pick(&[quiet.clone(), one.clone(), two.clone()], &[src("mailpit.log")]), Some(Sel::File(src("laravel.log"))));
        assert_eq!(first_pick(&[two, one], &[]), Some(Sel::Site(String::from("two.test"))));
        assert_eq!(first_pick(&[quiet.clone()], &[src("mailpit.log")]), Some(Sel::File(src("mailpit.log"))));
        assert_eq!(first_pick(&[quiet], &[]), None);
    }

    const LARAVEL: &str = "[2026-12-01 10:00:00] local.INFO: User logged in {\"id\":1}\n\
[2026-12-01 10:00:05] local.ERROR: SQLSTATE[42S02]: Base table or view not found: 1146 Table 'app.users' doesn't exist {\"exception\":\"[object] (Illuminate\\\\Database\\\\QueryException(code: 42S02): SQLSTATE[42S02] at D:\\\\app\\\\vendor\\\\laravel\\\\framework\\\\src\\\\Illuminate\\\\Database\\\\Connection.php:825)\n\
[stacktrace]\n\
#0 D:\\app\\vendor\\laravel\\framework\\src\\Illuminate\\Database\\Connection.php(779): Illuminate\\Database\\Connection->runQueryCallback()\n\
#1 D:\\app\\app\\Http\\Controllers\\UserController.php(20): Illuminate\\Database\\Query\\Builder->get()\n\
#2 {main}\n\
\"}\n\
[2026-12-01T10:00:09.123456+07:00] production.WARNING: Slow request [/report] 2.3 s\n\
[2026-12-01 10:00:10] testing.DEBUG:\n";

    #[test]
    fn laravel_entries_fold_traces() {
        let entries = parse(LARAVEL, Format::Laravel, "laravel.log");
        assert_eq!(entries.len(), 4, "{entries:#?}");
        assert_eq!((entries[0].level, entries[0].env.as_str()), (Level::Info, "local"));
        let err = &entries[1];
        assert_eq!(err.level, Level::Error);
        assert!(err.message.starts_with("SQLSTATE[42S02]: Base table"));
        assert_eq!(err.trace.len(), 5, "{:?}", err.trace);
        assert_eq!(err.trace[0], "[stacktrace]");
        assert!(err.trace[2].contains("UserController.php(20)"));
        assert_eq!((entries[2].level, entries[2].time.as_str()), (Level::Warning, "2026-12-01T10:00:09.123456+07:00"));
        assert_eq!((entries[3].level, entries[3].message.as_str()), (Level::Debug, ""));
        // A message that itself starts with "[" is not taken for a new entry.
        assert_eq!(laravel_head("[stacktrace]"), None);
        assert_eq!(laravel_head("[2026-12-01 10:00:00] not a level line"), None);
    }

    #[test]
    fn codeigniter_entries() {
        let ci4 = "CRITICAL - 2026-12-01 10:00:00 --> ErrorException: Undefined variable $user\n\
[Method: GET, Route: dashboard]\n\
in APPPATH\\Controllers\\Dashboard.php on line 21.\n\
 1 APPPATH\\Controllers\\Dashboard.php(21): CodeIgniter\\Debug\\Exceptions->errorHandler()\n\
 2 SYSTEMPATH\\CodeIgniter.php(933): App\\Controllers\\Dashboard->index()\n\
INFO - 2026-12-01 10:00:01 --> Controller \"App\\Controllers\\Home\" loaded.\n";
        let entries = parse(ci4, Format::CodeIgniter, "log-2026-12-01.log");
        assert_eq!(entries.len(), 2, "{entries:#?}");
        assert_eq!(entries[0].level, Level::Critical);
        assert_eq!(entries[0].trace.len(), 4);
        assert_eq!(entries[1].level, Level::Info);
        let ci3 = "<?php defined('BASEPATH') OR exit('No direct script access allowed'); ?>\n\n\
ERROR - 2026-12-01 09:59:59 --> Severity: Warning --> Undefined variable: row C:\\app\\application\\views\\home.php 12\n\
ERROR - 2026-12-01 10:00:00 --> Query error: Table 'db.x' doesn't exist - Invalid query: SELECT *\n\
FROM `x`\n\
DEBUG - 2026-12-01 10:00:01 --> Total execution time: 0.0123\n";
        let entries = parse(ci3, Format::CodeIgniter, "log-2026-12-01.php");
        assert_eq!(entries.len(), 3, "{entries:#?}");
        assert!(entries[0].message.starts_with("Severity: Warning"));
        assert_eq!(entries[1].trace, vec![String::from("FROM `x`")]);
        assert_eq!(entries[2].level, Level::Debug);
    }

    #[test]
    fn plain_lines_and_filters() {
        let text = "[Wed Dec 02 01:00:00.1 2026] [proxy_fcgi:error] [pid 1] AH01071: Got error 'PHP Fatal error'\n[Wed Dec 02 01:00:01 2026] [mpm_winnt:notice] [pid 2] AH00455: started\nPHP Warning:  Undefined variable\nStack trace:\n#0 {main}\n";
        let entries = parse(text, Format::Plain, "apache-error.log");
        assert_eq!(entries.iter().map(|e| e.level).collect::<Vec<_>>(), [Level::Critical, Level::Notice, Level::Warning]);
        assert_eq!(entries[2].trace.len(), 2);
        let mut view = LogView { entries: parse(LARAVEL, Format::Laravel, "l"), ..LogView::default() };
        view.level = Some(Level::Error);
        assert_eq!(view.visible().len(), 1);
        view.level = None;
        view.search = String::from("usercontroller");
        assert_eq!(view.visible().len(), 1, "search reaches the folded trace");
    }

    #[test]
    fn window_read_and_clear_view() {
        let dir = std::env::temp_dir().join(format!("glint-logview-{}", std::process::id()));
        fs::create_dir_all(dir.join("storage/logs")).unwrap();
        let file = dir.join("storage/logs/laravel.log");
        fs::write(&file, LARAVEL).unwrap();
        let sources = site_sources(&dir);
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].format, Format::Laravel);
        let mut view = LogView { sel: Some(Sel::File(sources[0].clone())), ..LogView::default() };
        view.load(&sources);
        assert_eq!(view.entries.len(), 4);
        for (path, len) in view.seen.clone() {
            view.from.insert(path, len);
        }
        view.load(&sources);
        assert!(view.entries.is_empty() && !view.changed());
        let mut f = fs::OpenOptions::new().append(true).open(&file).unwrap();
        let line = "[2026-12-01 11:00:00] local.ERROR: after clear\n";
        std::io::Write::write_all(&mut f, line.as_bytes()).unwrap();
        drop(f);
        assert!(view.changed());
        view.load(&sources);
        assert_eq!(view.entries.iter().map(|e| e.message.as_str()).collect::<Vec<_>>(), ["after clear"]);
        assert_eq!(fs::read_to_string(&file).unwrap().len(), LARAVEL.len() + line.len(), "clear view never touches the file");
        let _ = fs::remove_dir_all(dir);
    }

    /// A 100 MB Laravel log: reading and parsing the window takes well under a second, and
    /// An opened trace stays open when Follow reloads the file after a new entry.
    #[test]
    fn open_trace_survives_reload() {
        let dir = std::env::temp_dir().join(format!("glint-logkeep-{}", std::process::id()));
        fs::create_dir_all(dir.join("storage/logs")).unwrap();
        let file = dir.join("storage/logs/laravel.log");
        fs::write(&file, LARAVEL).unwrap();
        let sources = site_sources(&dir);
        let mut view = LogView::new();
        view.load(&sources);
        let key = view.keys[1].clone();
        view.open.insert(key.clone());
        let mut f = fs::OpenOptions::new().append(true).open(&file).unwrap();
        std::io::Write::write_all(&mut f, b"[2026-12-02 12:00:00] local.ERROR: new one\n").unwrap();
        drop(f);
        assert!(view.changed());
        view.load(&sources);
        assert_eq!(view.entries.last().unwrap().message, "new one");
        assert!(view.open.contains(&view.keys[1]) && view.open.contains(&key));
        let _ = fs::remove_dir_all(dir);
    }

    /// The Logs page with many sites: sites without logs fold into one line, both columns
    /// scroll inside the window and use its height, and a trace opened stays open after Follow.
    #[test]
    #[ignore]
    fn real_logs_page_layout() {
        let (mut env, settings) = super::super::scratch::env("logs-ui", &[], &[]);
        let base = super::super::scratch::root("logs-ui").join("www");
        let app = base.join("app");
        fs::create_dir_all(app.join("storage/logs")).unwrap();
        fs::create_dir_all(app.join("public")).unwrap();
        fs::write(app.join("artisan"), "<?php").unwrap();
        fs::write(app.join("storage/logs/laravel.log"), LARAVEL.repeat(40)).unwrap();
        let site = |host: &str, root: PathBuf| super::super::sites::Site { host: host.into(), root, php: String::new(), ssl: false, web: Default::default(), proxy: None, worker: false };
        env.sites = (0..40).map(|i| site(&format!("quiet{i}.test"), base.join(format!("q{i}")))).collect();
        env.sites.push(site("app.test", app.join("public")));
        let ctx = egui::Context::default();
        super::super::super::theme::install_fonts(&ctx);
        super::super::super::theme::apply(&ctx, &settings);
        let p = super::super::super::theme::Palette::from_settings(&settings);
        let input = || egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 1000.0))), ..Default::default() };
        let frame = |env: &mut EnvState| {
            let mut out = ctx.run_ui(input(), |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| env.show_logs(ui, &p));
            });
            out.textures_delta.clear();
            let mut text = String::new();
            for s in &out.shapes {
                if let egui::epaint::Shape::Text(t) = &s.shape {
                    text.push_str(&t.galley.job.text);
                    text.push('\n');
                }
            }
            text
        };
        frame(&mut env);
        let src = site_sources(&app).remove(0);
        env.logs_view.select_file(src);
        let last = env.logs_view.entries.iter().rposition(|e| !e.trace.is_empty()).unwrap();
        let key = env.logs_view.keys[last].clone();
        env.logs_view.open.insert(key);
        frame(&mut env);
        let before = frame(&mut env);
        assert!(before.contains("40 site(s) without framework logs"), "{before}");
        assert!(!before.contains("quiet7.test") && before.contains("#2 {main}") && before.matches("Hide trace").count() == 1, "{before}");
        let mut f = fs::OpenOptions::new().append(true).open(app.join("storage/logs/laravel.log")).unwrap();
        std::io::Write::write_all(&mut f, b"[2026-12-02 12:00:00] local.ERROR: after follow\n").unwrap();
        drop(f);
        env.logs_view.load(&site_sources(&app));
        frame(&mut env);
        let after = frame(&mut env);
        let shown = after.matches("Hide trace").count() == 1;
        let mut heights = (0.0, 0.0);
        let _ = ctx.run_ui(input(), |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                heights.0 = rest_height(ui);
                ui.add_space(150.0);
                heights.1 = rest_height(ui);
            });
        });
        println!("sites listed: {}, trace still open after reload: {shown}, room at top / below a 150 px header: {heights:?}", after.matches(".test").count());
        assert!(shown, "{after}");
        assert!(heights.0 > 900.0 && (heights.0 - heights.1 - 150.0).abs() < 1.0, "{heights:?}");
    }

    /// The entries card stays inside the page at narrow widths, with the list of logs shown
    /// or folded away behind its arrow.
    #[test]
    #[ignore]
    fn real_logs_page_fits_width() {
        let (mut env, settings) = super::super::scratch::env("logs-ui", &[], &[]);
        let app = super::super::scratch::root("logs-ui").join("www").join("app");
        fs::create_dir_all(app.join("storage/logs")).unwrap();
        fs::write(app.join("storage/logs/laravel.log"), LARAVEL.repeat(4)).unwrap();
        fs::write(app.join("artisan"), "<?php").unwrap();
        env.sites = vec![super::super::sites::Site { host: "a-rather-long-host-name-for-testing.test".into(), root: app.join("public"), php: String::new(), ssl: false, web: Default::default(), proxy: None, worker: false }];
        let ctx = egui::Context::default();
        super::super::super::theme::install_fonts(&ctx);
        super::super::super::theme::apply(&ctx, &settings);
        let p = super::super::super::theme::Palette::from_settings(&settings);
        env.logs_view.sel = Some(Sel::Site("a-rather-long-host-name-for-testing.test".into()));
        for (w, hidden) in [(800.0f32, false), (1000.0, false), (1280.0, false), (800.0, true)] {
            env.logs_view.sources_hidden = hidden;
            let input = || egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, 900.0))), ..Default::default() };
            let (mut right, mut text) = (0.0f32, String::new());
            for _ in 0..3 {
                let mut out = ctx.run_ui(input(), |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| env.show_logs(ui, &p));
                });
                out.textures_delta.clear();
                right = out.shapes.iter().map(|s| s.shape.visual_bounding_rect().right()).filter(|x| x.is_finite()).fold(0.0, f32::max);
                text = out.shapes.iter().filter_map(|s| match &s.shape { egui::epaint::Shape::Text(t) => Some(t.galley.job.text.clone()), _ => None }).collect::<Vec<_>>().join("
");
                if env.logs_view.entries.is_empty() { env.logs_view.load(&site_sources(&app)); }
            }
            println!("width {w}, list hidden {hidden}: rightmost shape at {right}");
            assert!(right <= w + 0.5, "width {w}, list hidden {hidden}: content reaches {right}");
            assert_eq!(text.contains("Sources"), !hidden, "{text}");
            assert!(text.contains("matching entries"), "{text}");
        }
    }

    /// an entry appended later shows up on the next poll.
    #[test]
    #[ignore]
    fn real_big_log() {
        let dir = super::super::scratch::root("logs").join("app");
        fs::create_dir_all(dir.join("storage/logs")).unwrap();
        let file = dir.join("storage/logs/laravel.log");
        {
            let mut f = std::io::BufWriter::new(fs::File::create(&file).unwrap());
            let block = LARAVEL.repeat(64);
            let mut written = 0usize;
            while written < 100 * 1024 * 1024 {
                std::io::Write::write_all(&mut f, block.as_bytes()).unwrap();
                written += block.len();
            }
        }
        let size = fs::metadata(&file).unwrap().len();
        let sources = site_sources(&dir);
        let mut view = LogView { sel: Some(Sel::File(sources[0].clone())), ..LogView::default() };
        let t = std::time::Instant::now();
        view.load(&sources);
        let took = t.elapsed();
        println!("{} MB log: {} entries parsed from the last 2 MB in {} ms", size / 1024 / 1024, view.entries.len(), took.as_millis());
        assert!(took < Duration::from_secs(1));
        let mut f = fs::OpenOptions::new().append(true).open(&file).unwrap();
        std::io::Write::write_all(&mut f, b"[2026-12-02 12:00:00] local.ERROR: appended while following\n").unwrap();
        drop(f);
        assert!(view.changed());
        let t = std::time::Instant::now();
        view.load(&sources);
        println!("follow reload: {} ms, last entry: {:?}", t.elapsed().as_millis(), view.entries.last().map(|e| &e.message));
        assert_eq!(view.entries.last().unwrap().message, "appended while following");
        let _ = fs::remove_file(file);
    }
}
