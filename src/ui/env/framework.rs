//! Which PHP framework a project folder holds, where its document root is, and the rules
//! that keep a web server from handing out secrets (`.env`, `.git`, Composer files, logs)
//! when the document root is the project folder itself (CodeIgniter 3, misconfigured sites).

use std::path::{Path, PathBuf};

use eframe::egui::{self, RichText, Ui};

use super::super::badge;
use super::super::theme::Palette;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Framework {
    Laravel,
    Ci4,
    Ci3,
    WordPress,
    Php,
    Static,
}

impl Framework {
    pub fn label(self) -> &'static str {
        match self {
            Self::Laravel => "Laravel",
            Self::Ci4 => "CodeIgniter 4",
            Self::Ci3 => "CodeIgniter 3",
            Self::WordPress => "WordPress",
            Self::Php => "PHP",
            Self::Static => "Static",
        }
    }

    /// Frameworks that serve from `public/` and keep everything else above it.
    fn public_dir(self) -> bool {
        matches!(self, Self::Laravel | Self::Ci4)
    }
}

/// `None` for a folder without any marker: the form then leaves the document root alone.
pub fn detect(dir: &Path) -> Option<Framework> {
    let file = |rel: &str| dir.join(rel).is_file();
    if file("artisan") {
        Some(Framework::Laravel)
    } else if file("spark") {
        Some(Framework::Ci4)
    } else if file("system/core/CodeIgniter.php") && file("index.php") {
        Some(Framework::Ci3)
    } else if file("wp-config.php") || file("wp-load.php") {
        Some(Framework::WordPress)
    } else if file("index.php") || file("composer.json") {
        Some(Framework::Php)
    } else if file("index.html") || file("index.htm") {
        Some(Framework::Static)
    } else {
        None
    }
}

/// The document root to preselect for a project folder.
pub fn docroot(dir: &Path) -> PathBuf {
    match detect(dir) {
        Some(fw) if fw.public_dir() => dir.join("public"),
        _ => dir.to_path_buf(),
    }
}

/// The project folder of a document root: `app\public` of a Laravel/CI4 app is `app`.
pub fn project_dir(root: &Path) -> PathBuf {
    let is_public = root.file_name().is_some_and(|n| n.eq_ignore_ascii_case("public"));
    match root.parent() {
        Some(parent) if is_public && detect(parent).is_some_and(Framework::public_dir) => parent.to_path_buf(),
        _ => root.to_path_buf(),
    }
}

/// Folders under a project-root document root that must never be served, relative and with
/// forward slashes. Empty for a `public/` document root: nothing private sits under it.
pub fn private_dirs(root: &Path) -> Vec<&'static str> {
    let fw = detect(root);
    let mut out: Vec<&'static str> = match fw {
        Some(Framework::Ci3) => vec!["application", "system"],
        Some(Framework::Laravel) => vec!["storage"],
        Some(Framework::Ci4) => vec!["writable"],
        _ => Vec::new(),
    };
    for logs in ["storage/logs", "writable/logs", "application/logs"] {
        if !out.iter().any(|d| logs.starts_with(&format!("{d}/"))) {
            out.push(logs);
        }
    }
    out.retain(|d| root.join(d).is_dir());
    out
}

/// Escapes a path for a PCRE pattern; separators become `/` as Apache spells them.
fn regex_path(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let text = text.trim_end_matches('/');
    let mut out = String::new();
    for c in text.chars() {
        if "\\.+*?()|[]{}^$#\"".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Lines inside a `<VirtualHost>`. `Files`/`DirectoryMatch` are merged after `.htaccess`, so
/// a project's own `.htaccess` cannot grant these back. Case-insensitive: Windows paths are.
pub fn apache_guard(root: &Path) -> String {
    let mut out = String::from(
        "    <FilesMatch \"(?i)^(\\.env.*|\\.git.*|composer\\.(json|lock))$\">\n        Require all denied\n    </FilesMatch>\n    <DirectoryMatch \"(?i)/\\.git(/|$)\">\n        Require all denied\n    </DirectoryMatch>\n",
    );
    let dirs = private_dirs(root);
    if !dirs.is_empty() {
        out.push_str(&format!(
            "    <DirectoryMatch \"(?i)^{}/({})(/|$)\">\n        Require all denied\n    </DirectoryMatch>\n",
            regex_path(root),
            dirs.join("|")
        ));
    }
    out
}

/// Locations inside a `server` block, placed before the PHP location so a `.php` file in a
/// private folder is refused instead of run. Dot files are already denied by the server block.
pub fn nginx_guard(root: &Path) -> String {
    let mut out = String::from("    location ~* /composer[.](json|lock)$ {\n        deny all;\n    }\n");
    let dirs = private_dirs(root);
    if !dirs.is_empty() {
        out.push_str(&format!("    location ~* ^/({})(/|$) {{\n        deny all;\n    }}\n", dirs.join("|")));
    }
    out
}

/// The site form's document-root row: what was detected in the folder and the root it suggests.
#[derive(Clone, Debug, Default)]
pub struct RootPick {
    /// The folder text the detection belongs to.
    folder: String,
    pub detected: Option<Framework>,
    pub docroot: String,
}

impl RootPick {
    /// For "Edit site": the folder field shows the project, this row the saved root.
    pub fn for_site(root: &Path) -> (String, Self) {
        let project = project_dir(root);
        let folder = project.display().to_string();
        let pick = Self { folder: folder.clone(), detected: detect(&project), docroot: root.display().to_string() };
        (folder, pick)
    }

    /// Re-detects when the folder text changed; a new folder replaces the document root.
    pub fn sync(&mut self, folder: &str) {
        let folder = folder.trim();
        if folder == self.folder {
            return;
        }
        self.folder = folder.to_string();
        let dir = PathBuf::from(folder);
        if folder.is_empty() || !dir.is_dir() {
            self.detected = None;
            self.docroot.clear();
            return;
        }
        self.detected = detect(&dir);
        self.docroot = docroot(&dir).display().to_string();
    }

    /// The document root to save: the edited row, or the folder when the row is empty.
    pub fn resolve(&self, folder: &Path) -> PathBuf {
        let root = self.docroot.trim();
        if root.is_empty() {
            folder.to_path_buf()
        } else {
            PathBuf::from(root)
        }
    }

    /// Two grid cells: label, then the editable root with the framework pill.
    pub fn row(&mut self, ui: &mut Ui, p: &Palette) {
        ui.label(RichText::new("Document root").color(p.muted).size(11.0));
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.docroot)
                    .margin(egui::Margin::symmetric(8, 5))
                    .hint_text("same as the folder")
                    .desired_width(320.0),
            );
            match self.detected {
                Some(fw) => badge(ui, fw.label(), p.accent, p).on_hover_text("Detected from the files in the folder"),
                None => badge(ui, "Unknown", p.idle_fill, p).on_hover_text("No framework marker found; the folder is served as is"),
            };
        });
        ui.end_row();
    }
}

#[cfg(test)]
mod tests {
    use super::super::sites::{Site, Web};
    use super::super::{apache, nginx};
    use super::*;
    use std::fs;

    fn fixture(tag: &str, files: &[&str], dirs: &[&str]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("glint-fw-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for d in dirs {
            fs::create_dir_all(dir.join(d)).unwrap();
        }
        for f in files {
            let path = dir.join(f);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "x").unwrap();
        }
        dir
    }

    #[test]
    fn detects_each_framework() {
        let cases: [(&str, &[&str], &[&str], Option<Framework>, bool); 7] = [
            ("laravel", &["artisan", "composer.json", ".env"], &["public", "storage/logs"], Some(Framework::Laravel), true),
            ("ci4", &["spark", "composer.json"], &["public", "writable/logs"], Some(Framework::Ci4), true),
            ("ci3", &["index.php", "system/core/CodeIgniter.php", ".env"], &["application/logs"], Some(Framework::Ci3), false),
            ("wp", &["index.php", "wp-config.php"], &["wp-includes"], Some(Framework::WordPress), false),
            ("php", &["index.php"], &[], Some(Framework::Php), false),
            ("static", &["index.html"], &[], Some(Framework::Static), false),
            ("empty", &[], &["src"], None, false),
        ];
        for (tag, files, dirs, want, public) in cases {
            let dir = fixture(tag, files, dirs);
            assert_eq!(detect(&dir), want, "{tag}");
            let root = docroot(&dir);
            assert_eq!(root, if public { dir.join("public") } else { dir.clone() }, "{tag}");
            assert_eq!(project_dir(&root), dir, "{tag}");
            let _ = fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn ci3_without_root_index_is_not_ci3() {
        let dir = fixture("ci3-noindex", &["system/core/CodeIgniter.php"], &[]);
        assert_eq!(detect(&dir), None);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn private_dirs_only_at_project_root() {
        let ci3 = fixture("priv-ci3", &["index.php", "system/core/CodeIgniter.php"], &["application/logs"]);
        assert_eq!(private_dirs(&ci3), vec!["application", "system"]);
        let laravel = fixture("priv-laravel", &["artisan"], &["public", "storage/logs"]);
        assert_eq!(private_dirs(&laravel), vec!["storage"]);
        assert!(private_dirs(&laravel.join("public")).is_empty());
        let plain = fixture("priv-plain", &["index.php"], &["storage/logs"]);
        assert_eq!(private_dirs(&plain), vec!["storage/logs"]);
        for dir in [ci3, laravel, plain] {
            let _ = fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn root_pick_follows_the_folder() {
        let dir = fixture("pick", &["artisan"], &["public"]);
        let mut pick = RootPick::default();
        pick.sync(&dir.display().to_string());
        assert_eq!(pick.detected, Some(Framework::Laravel));
        assert_eq!(PathBuf::from(&pick.docroot), dir.join("public"));
        // The row stays editable: the same folder does not overwrite an edit.
        pick.docroot = dir.display().to_string();
        pick.sync(&dir.display().to_string());
        assert_eq!(pick.resolve(&dir), dir);
        let (folder, again) = RootPick::for_site(&dir.join("public"));
        assert_eq!(PathBuf::from(folder), dir);
        assert_eq!(again.detected, Some(Framework::Laravel));
        pick.sync("Z:/does/not/exist");
        assert_eq!((pick.detected, pick.docroot.as_str()), (None, ""));
        let _ = fs::remove_dir_all(dir);
    }

    fn site(root: &Path, web: Web) -> Site {
        Site { host: String::from("ci3.test"), root: root.to_path_buf(), php: String::from("8.3"), ssl: true, web }
    }

    #[test]
    fn apache_vhost_denies_secrets_on_project_root() {
        let dir = fixture("ap (x)", &["index.php", "system/core/CodeIgniter.php", ".env"], &["application/logs"]);
        let cert = PathBuf::from("D:/g/c.pem");
        let key = PathBuf::from("D:/g/k.pem");
        let out = apache::vhost_conf(&site(&dir, Web::Apache), &[9930], 8080, 8443, Some((&cert, &key)), Path::new("D:/g/logs"), Path::new("D:/g/x.conf"), false);
        // Both the HTTP and the HTTPS vhost carry the rules.
        assert_eq!(out.matches("<FilesMatch \"(?i)^(\\.env.*|\\.git.*|composer\\.(json|lock))$\">").count(), 2, "{out}");
        assert_eq!(out.matches("<DirectoryMatch \"(?i)/\\.git(/|$)\">").count(), 2, "{out}");
        let escaped = regex_path(&dir);
        assert!(escaped.contains("ap \\(x\\)") && !escaped.contains(":\\"), "{escaped}");
        assert!(out.contains(&format!("<DirectoryMatch \"(?i)^{escaped}/(application|system)(/|$)\">")), "{out}");
        // A public/ root gets the file rules but no folder rule.
        let laravel = fixture("ap-laravel", &["artisan"], &["public", "storage/logs"]);
        let out = apache::vhost_conf(&site(&laravel.join("public"), Web::Apache), &[9930], 8080, 8443, None, Path::new("D:/g/logs"), Path::new("D:/g/x.conf"), false);
        assert_eq!(out.matches("Require all denied").count(), 3, "{out}");
        for d in [dir, laravel] {
            let _ = fs::remove_dir_all(d);
        }
    }

    #[test]
    fn nginx_server_denies_before_php() {
        let dir = fixture("ng", &["index.php", "system/core/CodeIgniter.php"], &["application/logs"]);
        let out = nginx::site_conf(&site(&dir, Web::Nginx), 8088, 8448, None, Path::new("D:/apps/nginx"), Path::new("D:/g/logs"), Path::new("D:/g/x.conf"));
        let guard = out.find("location ~* ^/(application|system)(/|$) {\n        deny all;").expect(&out);
        let composer = out.find("location ~* /composer[.](json|lock)$").expect(&out);
        let php = out.find("location ~ [^/]\\.php").unwrap();
        assert!(guard < php && composer < php, "{out}");
        assert!(out.contains("location ~ /\\.(?!well-known)"), "dot files (.env, .git): {out}");
        let _ = fs::remove_dir_all(dir);
    }

    /// A CodeIgniter 3 folder served from its root by the real Apache and Nginx of a scratch
    /// env root: the page works, every secret answers 403.
    #[test]
    #[ignore]
    fn real_ci3_secrets_are_403() {
        use super::super::paths::Kind;
        use super::super::scratch;
        let (http, nginx_http) = (18181, 18182);
        let ports = [("apache_http", http), ("apache_https", 18543), ("nginx_http", nginx_http), ("nginx_https", 18544), ("php_port_base", 30000)];
        let (mut env, _) = scratch::env("web", &ports, &[Kind::Php, Kind::Apache, Kind::Nginx]);
        let dir = scratch::root("web").join("ci3 site");
        let _ = fs::remove_dir_all(&dir);
        for (file, text) in [
            ("index.php", "<?php echo 'ci3 ok';"),
            ("system/core/CodeIgniter.php", "<?php echo 'core';"),
            (".env", "SECRET=1\n"),
            ("composer.json", "{}"),
            (".git/config", "[core]\n"),
            ("application/config/database.php", "<?php echo 'db';"),
            ("application/logs/log-2026-12-01.php", "ERROR - x"),
            ("assets/app.css", "body{}"),
        ] {
            let path = dir.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let php = env.active(Kind::Php).unwrap();
        env.sites = vec![site(&dir, Web::Apache), Site { host: String::from("ci3-nginx.test"), ..site(&dir, Web::Nginx) }];
        for s in env.sites.iter_mut() {
            s.php = php.clone();
            s.ssl = false;
        }
        env.start_web().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while !(super::super::super::services::port_open(http) && super::super::super::services::port_open(nginx_http)) {
            assert!(std::time::Instant::now() < deadline, "web ports did not open");
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        let mut failures = Vec::new();
        for (host, port, server) in [("ci3.test", http, "Apache"), ("ci3-nginx.test", nginx_http, "Nginx")] {
            for (path, want) in [
                ("/", "200"),
                ("/assets/app.css", "200"),
                ("/.env", "403"),
                ("/.ENV", "403"),
                ("/.git/config", "403"),
                ("/composer.json", "403"),
                ("/Composer.JSON", "403"),
                ("/application/config/database.php", "403"),
                ("/application/logs/log-2026-12-01.php", "403"),
                ("/system/core/CodeIgniter.php", "403"),
            ] {
                let got = scratch::status(host, port, path);
                println!("[{server}] GET {path} -> {got}");
                if got != want {
                    failures.push(format!("{server} {path}: {got}, want {want}"));
                }
            }
        }
        env.stop_stack();
        let _ = fs::remove_dir_all(&dir);
        assert!(failures.is_empty(), "{failures:?}");
    }
}
