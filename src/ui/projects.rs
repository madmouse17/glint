use std::fs;
use std::path::{Path, PathBuf};

const MARKERS: &[(&str, &str)] = &[
    ("Cargo.toml", "rust"),
    ("package.json", "node"),
    ("go.mod", "go"),
    ("pyproject.toml", "python"),
    ("requirements.txt", "python"),
    ("composer.json", "php"),
    ("pubspec.yaml", "flutter"),
    ("Gemfile", "ruby"),
    (".git", "git"),
    ("CMakeLists.txt", "cmake"),
    ("Makefile", "make"),
];

pub struct Project {
    pub name: String,
    pub path: PathBuf,
    pub kinds: Vec<&'static str>,
}

impl Project {
    pub fn title(&self) -> String {
        if self.kinds.is_empty() {
            self.name.clone()
        } else {
            format!("{}  ·  {}", self.name, self.kinds.join(" · "))
        }
    }
}

pub struct Projects {
    pub items: Vec<Project>,
    pub root: PathBuf,
    pub scanned: bool,
}

impl Projects {
    pub fn new(root: &Path) -> Self {
        let mut state = Self {
            items: Vec::new(),
            root: root.to_path_buf(),
            scanned: false,
        };
        state.refresh(root);
        state
    }

    pub fn refresh(&mut self, root: &Path) {
        self.root = root.to_path_buf();
        self.items.clear();
        self.scanned = true;
        let Ok(entries) = fs::read_dir(root) else {
            return;
        };
        let mut candidates = vec![root.to_path_buf()];
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                candidates.push(path);
            }
            if candidates.len() > 128 {
                break;
            }
        }
        for path in candidates {
            let kinds = detect(&path);
            if kinds.is_empty() {
                continue;
            }
            let name = path
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| path.display().to_string());
            self.items.push(Project { name, path, kinds });
            if self.items.len() >= 64 {
                break;
            }
        }
        self.items.sort_by_key(|p| p.name.to_lowercase());
    }
}

fn detect(path: &Path) -> Vec<&'static str> {
    let mut kinds = Vec::new();
    for (marker, kind) in MARKERS {
        if path.join(marker).exists() && !kinds.contains(kind) {
            kinds.push(*kind);
        }
    }
    kinds
}
