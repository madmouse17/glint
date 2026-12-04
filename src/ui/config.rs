use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use crate::err_text;

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub dark: bool,
    pub accent: usize,
    pub font_scale: f32,
    pub start_dir: PathBuf,
    pub dbx_path: String,
    /// Show DBX inside the Database page where the platform allows it.
    pub dbx_embed: bool,
    /// Close the DBX that glint started when glint exits.
    pub dbx_close_with_glint: bool,
    pub env_root: String,
    pub apache_http: u16,
    pub apache_https: u16,
    pub mysql_port: u16,
    pub php_port_base: u16,
    pub env_autostart: bool,
    pub sidebar_collapsed: bool,
    /// Background: "" = auto scene, "none", "builtin:<id>", or an image path.
    pub bg_image: String,
    pub bg_opacity: f32,
    pub bg_dim: f32,
    pub env_apache: bool,
    pub env_mysql: bool,
    /// `active_<kind slug>` -> version; missing means the newest installed.
    pub env_active: std::collections::BTreeMap<String, String>,
    /// `port_<key>` for the engines added after the first four port settings.
    pub env_ports: std::collections::BTreeMap<String, u16>,
    /// `use_<slug>`: does the engine join "Start stack"? Missing means yes.
    pub env_use: std::collections::BTreeMap<String, bool>,
    /// `default_web`: web server slug of new sites; empty = Auto.
    pub env_default_web: String,
    /// `default_db`: database server slug of new projects; empty = Auto.
    pub env_default_db: String,
    /// `crash_seen`: stamp of the crash log the last launch already reported.
    pub crash_seen: String,
    /// `tray`: show the tray icon.
    pub tray: bool,
    /// `tray_close`: closing the window keeps glint running in the tray.
    pub tray_close: bool,
    /// `tray_hint_seen`: the "still running in the tray" toast was shown once.
    pub tray_hint_seen: bool,
    /// Self-update preferences (`update_*` keys); the Updater owns the live copy.
    pub update: super::update::UpdateSettings,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            dark: true,
            accent: 0,
            font_scale: 1.0,
            start_dir: home_dir(),
            dbx_path: String::new(),
            dbx_embed: true,
            dbx_close_with_glint: false,
            env_root: String::new(),
            apache_http: super::env::port_default("apache_http"),
            apache_https: super::env::port_default("apache_https"),
            mysql_port: 3306,
            php_port_base: 9100,
            env_autostart: false,
            sidebar_collapsed: false,
            bg_image: String::new(),
            bg_opacity: 0.86,
            bg_dim: 0.35,
            env_apache: true,
            env_mysql: true,
            env_active: std::collections::BTreeMap::new(),
            env_ports: std::collections::BTreeMap::new(),
            env_use: std::collections::BTreeMap::new(),
            env_default_web: String::new(),
            env_default_db: String::new(),
            crash_seen: String::new(),
            tray: true,
            tray_close: true,
            tray_hint_seen: false,
            update: Default::default(),
        }
    }
}

impl Settings {
    /// A port by its engine-table key; the default when it was never saved.
    pub fn port(&self, key: &str) -> u16 {
        match key {
            "apache_http" => self.apache_http,
            "apache_https" => self.apache_https,
            "mysql_port" => self.mysql_port,
            "php_port_base" => self.php_port_base,
            _ => self.env_ports.get(key).copied().unwrap_or_else(|| super::env::port_default(key)),
        }
    }

    pub fn set_port(&mut self, key: &str, port: u16) {
        match key {
            "apache_http" => self.apache_http = port,
            "apache_https" => self.apache_https = port,
            "mysql_port" => self.mysql_port = port,
            "php_port_base" => self.php_port_base = port,
            _ => {
                self.env_ports.insert(key.to_string(), port);
            }
        }
    }

    pub fn uses(&self, slug: &str) -> bool {
        match slug {
            "apache" => self.env_apache,
            "mysql" => self.env_mysql,
            _ => self.env_use.get(slug).copied().unwrap_or(true),
        }
    }

    pub fn set_use(&mut self, slug: &str, on: bool) {
        match slug {
            "apache" => self.env_apache = on,
            "mysql" => self.env_mysql = on,
            _ => {
                self.env_use.insert(slug.to_string(), on);
            }
        }
    }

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

        settings.apply(&text);
        (settings, None)
    }

    fn apply(&mut self, text: &str) {
        let settings = self;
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
                "dbx_path" => settings.dbx_path = value,
                "dbx_embed" => settings.dbx_embed = value != "0",
                "dbx_close_with_glint" => settings.dbx_close_with_glint = value != "0",
                "env_root" => settings.env_root = value,
                "apache_http" => {
                    if let Ok(n) = value.parse() {
                        settings.apache_http = n;
                    }
                }
                "apache_https" => {
                    if let Ok(n) = value.parse() {
                        settings.apache_https = n;
                    }
                }
                "mysql_port" => {
                    if let Ok(n) = value.parse() {
                        settings.mysql_port = n;
                    }
                }
                "php_port_base" => {
                    if let Ok(n) = value.parse() {
                        settings.php_port_base = n;
                    }
                }
                "env_autostart" => settings.env_autostart = value != "0",
                "sidebar_collapsed" => settings.sidebar_collapsed = value != "0",
                "bg_image" => settings.bg_image = value,
                "bg_opacity" => {
                    if let Ok(n) = value.parse::<f32>() {
                        settings.bg_opacity = n.clamp(0.8, 1.0);
                    }
                }
                "bg_dim" => {
                    if let Ok(n) = value.parse::<f32>() {
                        settings.bg_dim = n.clamp(0.0, 0.9);
                    }
                }
                "env_apache" => settings.env_apache = value != "0",
                "env_mysql" => settings.env_mysql = value != "0",
                "default_web" => settings.env_default_web = value,
                "default_db" => settings.env_default_db = value,
                "crash_seen" => settings.crash_seen = value,
                "tray" => settings.tray = value != "0",
                "tray_close" => settings.tray_close = value != "0",
                "tray_hint_seen" => settings.tray_hint_seen = value != "0",
                _ if key.starts_with("active_") && !value.is_empty() => {
                    settings.env_active.insert(key["active_".len()..].to_string(), value);
                }
                _ if key.starts_with("port_") => {
                    if let Ok(n) = value.parse() {
                        settings.env_ports.insert(key["port_".len()..].to_string(), n);
                    }
                }
                _ if key.starts_with("use_") => {
                    settings.env_use.insert(key["use_".len()..].to_string(), value != "0");
                }
                _ => {
                    let _ = line_no;
                    settings.update.apply(key, &value);
                }
            }
        }
    }

    pub fn save(&self) -> Result<(), String> {
        let path = config_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Could not create {}: {}", parent.display(), err_text(&e)))?;
        }
        let out = self.to_text();

        let tmp = path.with_extension("conf.tmp");
        fs::write(&tmp, out)
            .map_err(|e| format!("Could not write {}: {}", tmp.display(), err_text(&e)))?;
        fs::rename(&tmp, &path)
            .map_err(|e| format!("Could not replace {}: {}", path.display(), err_text(&e)))
    }

    fn to_text(&self) -> String {
        let mut out = String::from("# glint config v1\n");
        out.push_str(&format!("dark\t{}\n", u8::from(self.dark)));
        out.push_str(&format!("accent\t{}\n", self.accent));
        out.push_str(&format!("font_scale\t{}\n", self.font_scale));
        out.push_str(&format!("start_dir\t{}\n", escape(&self.start_dir.to_string_lossy())));
        out.push_str(&format!("dbx_path\t{}\n", escape(&self.dbx_path)));
        out.push_str(&format!("dbx_embed\t{}\n", u8::from(self.dbx_embed)));
        out.push_str(&format!("dbx_close_with_glint\t{}\n", u8::from(self.dbx_close_with_glint)));
        out.push_str(&format!("env_root\t{}\n", escape(&self.env_root)));
        out.push_str(&format!("apache_http\t{}\n", self.apache_http));
        out.push_str(&format!("apache_https\t{}\n", self.apache_https));
        out.push_str(&format!("mysql_port\t{}\n", self.mysql_port));
        out.push_str(&format!("php_port_base\t{}\n", self.php_port_base));
        out.push_str(&format!("env_autostart\t{}\n", u8::from(self.env_autostart)));
        out.push_str(&format!("sidebar_collapsed	{}
", u8::from(self.sidebar_collapsed)));
        out.push_str(&format!("bg_image\t{}\n", escape(&self.bg_image)));
        out.push_str(&format!("bg_opacity\t{}\n", self.bg_opacity));
        out.push_str(&format!("bg_dim\t{}\n", self.bg_dim));
        out.push_str(&format!("env_apache\t{}\n", u8::from(self.env_apache)));
        out.push_str(&format!("env_mysql\t{}\n", u8::from(self.env_mysql)));
        out.push_str(&format!("default_web	{}
", escape(&self.env_default_web)));
        out.push_str(&format!("default_db	{}
", escape(&self.env_default_db)));
        out.push_str(&format!("crash_seen\t{}\n", escape(&self.crash_seen)));
        out.push_str(&format!("tray\t{}\n", u8::from(self.tray)));
        out.push_str(&format!("tray_close\t{}\n", u8::from(self.tray_close)));
        out.push_str(&format!("tray_hint_seen\t{}\n", u8::from(self.tray_hint_seen)));
        for (kind, ver) in &self.env_active {
            out.push_str(&format!("active_{kind}\t{}\n", escape(ver)));
        }
        for (key, port) in &self.env_ports {
            out.push_str(&format!("port_{key}\t{port}\n"));
        }
        for (slug, on) in &self.env_use {
            out.push_str(&format!("use_{slug}\t{}\n", u8::from(*on)));
        }
        for (key, value) in self.update.to_pairs() {
            out.push_str(&format!("{key}\t{}\n", escape(&value)));
        }
        out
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_files_keys_ignored() {
        let mut parsed = Settings::default();
        parsed.apply("# glint config v1\nshow_hidden\t1\nsort\tsize\nrow_height\t40\nmysql_port\t3310\n");
        assert_eq!(parsed.mysql_port, 3310);
    }

    #[test]
    fn env_settings_roundtrip() {
        let mut settings = Settings::default();
        settings.mysql_port = 3306;
        settings.php_port_base = 9100;
        settings.env_root = String::new();
        settings.apache_http = 8080;
        settings.apache_https = 8443;
        settings.env_autostart = true;
        settings.sidebar_collapsed = true;
        settings.env_mysql = false;
        settings.dbx_embed = false;
        settings.dbx_close_with_glint = true;
        settings.env_active.insert(String::from("php"), String::from("8.3.37"));
        settings.env_default_web = String::from("nginx");
        settings.env_default_db = String::from("mariadb");
        settings.update.apply("update_mode", "auto");
        settings.update.skipped = String::from("0.3.0");
        let text = settings.to_text();
        let mut parsed = Settings::default();
        parsed.apply(&text);
        assert_eq!(parsed.mysql_port, 3306);
        assert_eq!(parsed.php_port_base, 9100);
        assert_eq!(parsed.env_root, "");
        assert_eq!((parsed.apache_http, parsed.apache_https), (settings.apache_http, settings.apache_https));
        assert!(parsed.env_autostart);
        assert!(parsed.sidebar_collapsed);
        assert_eq!(parsed.update, settings.update);
        assert!(parsed.env_apache && !parsed.env_mysql);
        assert!(!parsed.dbx_embed && parsed.dbx_close_with_glint);
        assert_eq!(parsed.env_active.get("php").map(String::as_str), Some("8.3.37"));
        assert_eq!((parsed.env_default_web.as_str(), parsed.env_default_db.as_str()), ("nginx", "mariadb"));
        // Missing keys mean Auto.
        assert_eq!((Settings::default().env_default_web, Settings::default().env_default_db), (String::new(), String::new()));
    }

    #[test]
    fn tray_settings_roundtrip() {
        let defaults = Settings::default();
        assert!(defaults.tray && defaults.tray_close && !defaults.tray_hint_seen);
        let mut settings = Settings::default();
        settings.tray = false;
        settings.tray_close = false;
        settings.tray_hint_seen = true;
        let mut parsed = Settings::default();
        parsed.apply(&settings.to_text());
        assert!(!parsed.tray && !parsed.tray_close && parsed.tray_hint_seen);
        // A config written before the tray existed keeps the defaults.
        let mut old = Settings::default();
        old.apply("# glint config v1\ndark\t1\n");
        assert!(old.tray && old.tray_close && !old.tray_hint_seen);
    }

    #[test]
    fn background_settings_roundtrip() {
        let mut settings = Settings::default();
        settings.bg_image = String::from("C:\\pics\\bg one.png");
        settings.bg_opacity = 0.9;
        settings.bg_dim = 0.5;
        let mut parsed = Settings::default();
        parsed.apply(&settings.to_text());
        assert_eq!(parsed.bg_image, settings.bg_image);
        assert_eq!(parsed.bg_opacity, 0.9);
        assert_eq!(parsed.bg_dim, 0.5);
        parsed.apply("bg_opacity\t0.1\nbg_dim\t7\n");
        assert_eq!((parsed.bg_opacity, parsed.bg_dim), (0.8, 0.9));
    }
}
