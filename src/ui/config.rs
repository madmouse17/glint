use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use crate::err_text;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortKey {
    Name,
    Size,
    Modified,
    Mode,
}

impl SortKey {
    pub const ALL: [Self; 4] = [Self::Name, Self::Size, Self::Modified, Self::Mode];

    pub fn label(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::Size => "Size",
            Self::Modified => "Modified",
            Self::Mode => "Mode",
        }
    }

    pub fn config_value(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Size => "size",
            Self::Modified => "modified",
            Self::Mode => "mode",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "name" => Some(Self::Name),
            "size" => Some(Self::Size),
            "modified" => Some(Self::Modified),
            "mode" => Some(Self::Mode),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub dark: bool,
    pub accent: usize,
    pub font_scale: f32,
    pub start_dir: PathBuf,
    pub show_hidden: bool,
    pub human: bool,
    pub dirs_first: bool,
    pub sort: SortKey,
    pub ascending: bool,
    pub row_height: f32,
    pub dbx_path: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            dark: true,
            accent: 0,
            font_scale: 1.0,
            start_dir: home_dir(),
            show_hidden: false,
            human: true,
            dirs_first: true,
            sort: SortKey::Name,
            ascending: true,
            row_height: 32.0,
            dbx_path: String::new(),
        }
    }
}

impl Settings {
    pub fn load() -> (Self, Option<String>) {
        let mut settings = Self::default();
        let path = config_path();
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (settings, None),
            Err(e) => {
                return (
                    settings,
                    Some(format!("Could not read {}: {}", path.display(), err_text(&e))),
                )
            }
        };

        for (line_no, line) in text.lines().enumerate() {
            let line = line.trim_end_matches('\r');
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, raw)) = line.split_once('\t') else {
                continue;
            };
            let value = unescape(raw);
            match key {
                "dark" => settings.dark = value != "0",
                "accent" => {
                    if let Ok(n) = value.parse::<usize>() {
                        if n < crate::ui::theme::ACCENTS.len() {
                            settings.accent = n;
                        }
                    }
                }
                "font_scale" => {
                    if let Ok(n) = value.parse::<f32>() {
                        if (0.75..=1.5).contains(&n) {
                            settings.font_scale = n;
                        }
                    }
                }
                "start_dir" => {
                    if !value.is_empty() {
                        settings.start_dir = PathBuf::from(value);
                    }
                }
                "show_hidden" => settings.show_hidden = value != "0",
                "human" => settings.human = value != "0",
                "dirs_first" => settings.dirs_first = value != "0",
                "sort" => {
                    if let Some(sort) = SortKey::parse(&value) {
                        settings.sort = sort;
                    }
                }
                "ascending" => settings.ascending = value != "0",
                "row_height" => {
                    if let Ok(n) = value.parse::<f32>() {
                        if (24.0..=48.0).contains(&n) {
                            settings.row_height = n;
                        }
                    }
                }
                "dbx_path" => settings.dbx_path = value,
                _ => {
                    let _ = line_no;
                }
            }
        }
        (settings, None)
    }

    pub fn save(&self) -> Result<(), String> {
        let path = config_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Could not create {}: {}", parent.display(), err_text(&e)))?;
        }
        let mut out = String::from("# glint config v1\n");
        out.push_str(&format!("dark\t{}\n", u8::from(self.dark)));
        out.push_str(&format!("accent\t{}\n", self.accent));
        out.push_str(&format!("font_scale\t{}\n", self.font_scale));
        out.push_str(&format!("start_dir\t{}\n", escape(&self.start_dir.to_string_lossy())));
        out.push_str(&format!("show_hidden\t{}\n", u8::from(self.show_hidden)));
        out.push_str(&format!("human\t{}\n", u8::from(self.human)));
        out.push_str(&format!("dirs_first\t{}\n", u8::from(self.dirs_first)));
        out.push_str(&format!("sort\t{}\n", self.sort.config_value()));
        out.push_str(&format!("ascending\t{}\n", u8::from(self.ascending)));
        out.push_str(&format!("row_height\t{}\n", self.row_height));
        out.push_str(&format!("dbx_path\t{}\n", escape(&self.dbx_path)));

        let tmp = path.with_extension("conf.tmp");
        fs::write(&tmp, out)
            .map_err(|e| format!("Could not write {}: {}", tmp.display(), err_text(&e)))?;
        fs::rename(&tmp, &path)
            .map_err(|e| format!("Could not replace {}: {}", path.display(), err_text(&e)))
    }
}

pub fn config_path() -> PathBuf {
    config_dir().join("config.conf")
}

pub fn config_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Some(base) = env::var_os("APPDATA") {
            return PathBuf::from(base).join("glint");
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = env::var_os("HOME") {
            return PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("glint");
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Some(base) = env::var_os("XDG_CONFIG_HOME") {
            if !base.is_empty() {
                return PathBuf::from(base).join("glint");
            }
        }
        if let Some(home) = env::var_os("HOME") {
            return PathBuf::from(home).join(".config").join("glint");
        }
    }
    PathBuf::from(".glint")
}

pub fn home_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Some(home) = env::var_os("USERPROFILE") {
            return PathBuf::from(home);
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Some(home) = env::var_os("HOME") {
            return PathBuf::from(home);
        }
    }
    env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

pub fn user_name() -> String {
    #[cfg(target_os = "windows")]
    {
        if let Some(name) = env::var_os("USERNAME") {
            return name.to_string_lossy().into_owned();
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Some(name) = env::var_os("USER") {
            return name.to_string_lossy().into_owned();
        }
    }
    String::from("-")
}

pub fn canonical_dir(path: &Path) -> Option<PathBuf> {
    fs::canonicalize(path).ok()
}

pub(crate) fn escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(c),
        }
    }
    out
}

pub(crate) fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}
