//! Releases: the pinned ones from the engine table, the full version lists read from each
//! source's index, and the on-disk cache of those lists.

use std::cmp::Ordering;
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::{json, Value};

use super::engines::{self, Index, Source, ENGINES};
use super::paths::Kind;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub kind: Kind,
    pub version: String,
    pub url: String,
    pub sha256: Option<String>,
    pub file: String,
    /// Tried in order when `url` fails.
    pub mirrors: Vec<String>,
    /// `latest`, `LTS Krypton`, `stable`, `until 2028-06-04`, ...
    pub tags: Vec<String>,
}

impl Release {
    pub fn new(kind: Kind, version: &str, url: &str) -> Self {
        Self {
            kind,
            version: version.to_string(),
            url: url.to_string(),
            sha256: None,
            file: url.rsplit('/').next().unwrap_or(url).to_string(),
            mirrors: Vec::new(),
            tags: Vec::new(),
        }
    }

    fn tagged(mut self, tag: impl Into<String>) -> Self {
        self.tags.push(tag.into());
        self
    }
}

/// The pinned releases of `kind` for this machine: what glint knows without the network.
pub fn pinned(kind: Kind) -> Vec<Release> {
    let Some(source) = engines::get(kind).source() else {
        return Vec::new();
    };
    source
        .pins
        .iter()
        .map(|pin| {
            // A `system:` engine (Apache on Linux/macOS) takes the installed version, so
            // `apps/apache-<ver>` names what actually runs; the pin's stays when none is found.
            let version = match pin.url.starts_with("system:") {
                true => super::fetch::system_engine(kind).map_or_else(|| pin.version.to_string(), |(found, _)| found),
                false => pin.version.to_string(),
            };
            Release { sha256: pin.sha256.map(str::to_string), ..Release::new(kind, &version, pin.url) }
        })
        .collect()
}

/// URLs of the extra archives a release needs besides `url` (see `Source::parts`).
pub fn parts(kind: Kind, version: &str) -> Vec<String> {
    let Some(source) = engines::get(kind).source() else {
        return Vec::new();
    };
    source.parts.iter().filter_map(|p| expand(p, version, None, None)).collect()
}

pub fn builtin() -> Vec<Release> {
    Kind::ALL.into_iter().flat_map(pinned).collect()
}

/// Fills `{v}`, `{mm}`, `{tag}`, `{m}` and `{m+}` (what follows the `+` of the middle:
/// python-build-standalone's release tag); `None` when the pattern needs a value that is missing.
pub fn expand(pattern: &str, version: &str, tag: Option<&str>, middle: Option<&str>) -> Option<String> {
    if pattern.is_empty() {
        return None;
    }
    let mm = version.split('.').take(2).collect::<Vec<_>>().join(".");
    let mut out = pattern.replace("{v}", version).replace("{mm}", &mm);
    if let Some(tag) = tag {
        out = out.replace("{tag}", tag);
    }
    if let Some(middle) = middle {
        out = out.replace("{m+}", middle.split_once('+').map_or("", |(_, build)| build)).replace("{m}", middle);
    }
    (!out.contains('{')).then_some(out)
}

fn from_pattern(kind: Kind, source: &Source, version: &str, middle: Option<&str>) -> Option<Release> {
    let url = expand(source.url, version, None, middle)?;
    let mut rel = Release::new(kind, version, &url);
    rel.mirrors = source.mirrors.iter().filter_map(|m| expand(m, version, None, middle)).collect();
    if let Some(tag) = source.tagger.and_then(|f| f(version)) {
        rel.tags.push(tag.to_string());
    }
    Some(rel)
}

/// A release for a version the user typed, when the source has a predictable URL.
pub fn typed(kind: Kind, version: &str) -> Option<Release> {
    let source = engines::get(kind).source()?;
    if !valid_version(version) {
        return None;
    }
    from_pattern(kind, source, version, None)
}

/// Can `typed` build a URL for this kind?
pub fn accepts_typed(kind: Kind) -> bool {
    typed(kind, "1.0.0").is_some()
}

fn tag_version(pattern: &str, tag: &str) -> Option<String> {
    let (pre, post) = pattern.split_once("{v}")?;
    let version = tag.strip_prefix(pre)?.strip_suffix(post)?;
    valid_version(version).then(|| version.to_string())
}

fn github_source(kind: Kind) -> Option<(&'static Source, &'static str)> {
    let source = engines::get(kind).source()?;
    match source.index {
        Index::Github { tag, .. } => Some((source, tag)),
        _ => None,
    }
}

/// GitHub API JSON, one release or a list: the asset named like the source's URL pattern,
/// with the sha256 GitHub publishes as the asset `digest`.
pub fn github_releases(text: &str, kind: Kind) -> Vec<Release> {
    let Some((source, tag_pattern)) = github_source(kind) else {
        return Vec::new();
    };
    let Ok(root) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let items = match root {
        Value::Array(items) => items,
        other => vec![other],
    };
    let mut out = Vec::new();
    for item in &items {
        let Some(version) = item.get("tag_name").and_then(Value::as_str).and_then(|t| tag_version(tag_pattern, t)) else {
            continue;
        };
        let Some(mut rel) = from_pattern(kind, source, &version, None) else {
            continue;
        };
        let assets = item.get("assets").and_then(Value::as_array).cloned().unwrap_or_default();
        let Some(asset) = assets.iter().find(|a| a.get("name").and_then(Value::as_str) == Some(rel.file.as_str())) else {
            continue;
        };
        if let Some(url) = asset.get("browser_download_url").and_then(Value::as_str) {
            rel.url = url.to_string();
        }
        rel.sha256 = asset
            .get("digest")
            .and_then(Value::as_str)
            .and_then(|d| d.strip_prefix("sha256:"))
            .map(str::to_string);
        if item.get("prerelease").and_then(Value::as_bool) == Some(true) {
            rel.tags.push(String::from("prerelease"));
        }
        out.push(rel);
    }
    out
}

/// `releases/latest` from the GitHub API -> the asset of DBX or Hurl for this machine.
#[cfg(all(test, windows))]
pub fn github_latest(text: &str, kind: Kind) -> Vec<Release> {
    github_releases(text, kind).into_iter().take(1).collect()
}

/// `releases.atom` (no API rate limit): tags only, URLs from the pattern.
pub fn github_atom(text: &str, kind: Kind) -> Vec<Release> {
    let Some((source, tag_pattern)) = github_source(kind) else {
        return Vec::new();
    };
    let mut out: Vec<Release> = Vec::new();
    for part in text.split("/releases/tag/").skip(1) {
        let tag = part.split(['"', '<', '\'']).next().unwrap_or("");
        let Some(version) = tag_version(tag_pattern, tag) else { continue };
        if out.iter().any(|r| r.version == version) {
            continue;
        }
        out.extend(from_pattern(kind, source, &version, None));
    }
    out
}

/// Every `prefix<middle>suffix` in `text`: (version, middle). The version is the leading
/// digits and dots of the middle; a letter right after them (`3.16.0a3`) is a pre-release.
pub fn scan(text: &str, prefix: &str, suffix: &str, must: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for part in text.split(prefix).skip(1) {
        let Some(end) = part.find(suffix) else { continue };
        let middle = &part[..end];
        if middle.len() > 48 || !middle.contains(must) || !middle.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-+".contains(&b)) {
            continue;
        }
        let version: String = middle.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
        if middle[version.len()..].starts_with(|c: char| c.is_ascii_alphabetic()) {
            continue;
        }
        let version = version.trim_end_matches('.');
        if valid_version(version) && !out.iter().any(|(v, _)| v == version) {
            out.push((version.to_string(), middle.to_string()));
        }
    }
    out
}

fn from_scan(kind: Kind, source: &Source, text: &str, prefix: &str, suffix: &str, must: &str) -> Vec<Release> {
    scan(text, prefix, suffix, must)
        .iter()
        .filter_map(|(version, middle)| from_pattern(kind, source, version, Some(middle)))
        .collect()
}

/// Older patch releases: `php-7.4.33-nts-Win32-vc15-x64.zip` in the `archives/` listing.
pub fn php_archives(text: &str) -> Vec<Release> {
    scan(text, "php-", "-x64.zip", "-nts-Win32-")
        .iter()
        .map(|(version, middle)| {
            let url = format!("https://windows.php.net/downloads/releases/archives/php-{middle}-x64.zip");
            Release::new(Kind::Php, version, &url).tagged("archive")
        })
        .collect()
}

/// `https://nodejs.org/dist/index.json`: releases that ship the `files` entry.
pub fn node_dist(text: &str, kind: Kind, files: &str) -> Vec<Release> {
    let Some(source) = engines::get(kind).source() else {
        return Vec::new();
    };
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in &items {
        let Some(version) = item.get("version").and_then(Value::as_str).map(|v| v.trim_start_matches('v')) else {
            continue;
        };
        let listed = item
            .get("files")
            .and_then(Value::as_array)
            .is_some_and(|list| list.iter().any(|f| f.as_str() == Some(files)));
        if !listed || !valid_version(version) {
            continue;
        }
        let Some(mut rel) = from_pattern(kind, source, version, None) else { continue };
        if let Some(name) = item.get("lts").and_then(Value::as_str) {
            rel.tags.push(format!("LTS {name}"));
        }
        if item.get("security").and_then(Value::as_bool) == Some(true) {
            rel.tags.push(String::from("security"));
        }
        out.push(rel);
    }
    out
}

/// MariaDB `rest-api/mariadb/`: (major id, tags) of every listed series.
pub fn mariadb_majors(text: &str) -> Vec<(String, Vec<String>)> {
    let Ok(root) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let list = root.get("major_releases").and_then(Value::as_array).cloned().unwrap_or_default();
    list.iter()
        .filter_map(|m| {
            let id = m.get("release_id")?.as_str()?.to_string();
            let mut tags = Vec::new();
            match m.get("release_status").and_then(Value::as_str) {
                Some("Stable") | None => {}
                Some(other) => tags.push(other.to_string()),
            }
            if m.get("release_support_type").and_then(Value::as_str) == Some("Long Term Support") {
                tags.push(String::from("LTS"));
            }
            if let Some(date) = m.get("release_eol_date").and_then(Value::as_str) {
                tags.push(format!("until {date}"));
            }
            Some((id, tags))
        })
        .collect()
}

/// MariaDB `rest-api/mariadb/<major>/`: the releases that have a `mariadb-<ver><suffix>` file.
pub fn mariadb_releases(text: &str, kind: Kind, suffix: &str, tags: &[String]) -> Vec<Release> {
    let Some(source) = engines::get(kind).source() else {
        return Vec::new();
    };
    let Ok(root) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let Some(releases) = root.get("releases").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (version, body) in releases {
        let name = format!("mariadb-{version}{suffix}");
        let files = body.get("files").and_then(Value::as_array).cloned().unwrap_or_default();
        let Some(file) = files.iter().find(|f| f.get("file_name").and_then(Value::as_str) == Some(name.as_str())) else {
            continue;
        };
        if !valid_version(version) {
            continue;
        }
        let Some(mut rel) = from_pattern(kind, source, version, None) else { continue };
        rel.sha256 = file
            .get("checksum")
            .and_then(|c| c.get("sha256sum"))
            .and_then(Value::as_str)
            .map(str::to_string);
        rel.tags = tags.to_vec();
        out.push(rel);
    }
    out
}

/// `https://go.dev/dl/?mode=json&include=all`: the archive for (os, arch) with its sha256.
pub fn go_dl(text: &str, kind: Kind, os: &str, arch: &str) -> Vec<Release> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in &items {
        let Some(version) = item.get("version").and_then(Value::as_str).and_then(|v| v.strip_prefix("go")) else {
            continue;
        };
        if !valid_version(version) {
            continue;
        }
        let files = item.get("files").and_then(Value::as_array).cloned().unwrap_or_default();
        let field = |f: &Value, key: &str| f.get(key).and_then(Value::as_str).map(str::to_string);
        let Some(file) = files.iter().find(|f| {
            field(f, "os").as_deref() == Some(os) && field(f, "arch").as_deref() == Some(arch) && field(f, "kind").as_deref() == Some("archive")
        }) else {
            continue;
        };
        let Some(name) = field(file, "filename") else { continue };
        let mut rel = Release::new(kind, version, &format!("https://go.dev/dl/{name}"));
        rel.sha256 = field(file, "sha256");
        out.push(rel);
    }
    out
}

/// `https://ziglang.org/download/index.json`: `{"<version>": {"<target>": {"tarball", "shasum"}}}`.
/// `master` (a nightly) is no version and is dropped.
pub fn zig_index(text: &str, kind: Kind, target: &str) -> Vec<Release> {
    let Ok(Value::Object(root)) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (version, item) in &root {
        let build = item.get(target);
        let Some(url) = build.and_then(|b| b.get("tarball")).and_then(Value::as_str).filter(|u| u.starts_with("https://")) else {
            continue;
        };
        if !valid_version(version) {
            continue;
        }
        let mut rel = Release::new(kind, version, url);
        rel.sha256 = build.and_then(|b| b.get("shasum")).and_then(Value::as_str).map(str::to_string);
        out.push(rel);
    }
    out
}

/// A JSON object with an array of version strings under `key`; pre-releases are dropped.
pub fn json_list(text: &str, kind: Kind, key: &str) -> Vec<Release> {
    let Some(source) = engines::get(kind).source() else {
        return Vec::new();
    };
    let Ok(root) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let list = root.get(key).and_then(Value::as_array).cloned().unwrap_or_default();
    list.iter()
        .filter_map(Value::as_str)
        .filter(|v| valid_version(v))
        .filter_map(|v| from_pattern(kind, source, v, None))
        .collect()
}

/// Flutter `releases_<os>.json`: stable archives (pre-release names are not plain versions)
/// built for `arch`; older entries carry no `dart_sdk_arch` and are x64.
pub fn flutter_releases(text: &str, kind: Kind, arch: &str) -> Vec<Release> {
    let Ok(root) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let Some(base) = root.get("base_url").and_then(Value::as_str) else {
        return Vec::new();
    };
    let list = root.get("releases").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut out: Vec<Release> = Vec::new();
    for item in &list {
        let field = |key: &str| item.get(key).and_then(Value::as_str);
        let (Some(version), Some(archive)) = (field("version").map(|v| v.trim_start_matches('v')), field("archive")) else {
            continue;
        };
        if field("channel") != Some("stable") || field("dart_sdk_arch").unwrap_or("x64") != arch || !valid_version(version) || archive.contains("..") || out.iter().any(|r| r.version == version) {
            continue;
        }
        let mut rel = Release::new(kind, version, &format!("{base}/{archive}"));
        rel.sha256 = field("sha256").map(str::to_string);
        rel.tags.push(String::from("stable"));
        if let Some(dart) = field("dart_sdk_version") {
            rel.tags.push(format!("Dart {}", dart.split(' ').next().unwrap_or(dart)));
        }
        out.push(rel);
    }
    out
}

/// Adoptium `info/available_releases`: (every feature release, the LTS ones).
pub fn temurin_features(text: &str) -> (Vec<u64>, Vec<u64>) {
    let root: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    let list = |key: &str| -> Vec<u64> {
        root.get(key).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_u64).collect()).unwrap_or_default()
    };
    (list("available_releases"), list("available_lts_releases"))
}

/// Adoptium `assets/feature_releases/<n>/ga`: the JDK archive of every build (a zip on
/// Windows, a tar.gz elsewhere; never the installer), with sha256.
pub fn temurin_releases(text: &str, kind: Kind, lts: bool) -> Vec<Release> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let mut out: Vec<Release> = Vec::new();
    for item in &items {
        let Some(data) = item.get("version_data") else { continue };
        let part = |key: &str| data.get(key).and_then(Value::as_u64);
        let (Some(major), Some(minor), Some(security)) = (part("major"), part("minor"), part("security")) else {
            continue;
        };
        let mut version = format!("{major}.{minor}.{security}");
        if let Some(patch) = part("patch") {
            version.push_str(&format!(".{patch}"));
        }
        let binaries = item.get("binaries").and_then(Value::as_array).cloned().unwrap_or_default();
        let package = binaries
            .iter()
            .filter_map(|b| b.get("package"))
            .find(|p| p.get("link").and_then(Value::as_str).is_some_and(|l| l.starts_with("https://") && (l.ends_with(".zip") || l.ends_with(".tar.gz"))));
        let Some(package) = package else { continue };
        if out.iter().any(|r| r.version == version) {
            continue;
        }
        let mut rel = Release::new(kind, &version, package.get("link").and_then(Value::as_str).unwrap_or_default());
        // `%2B` in the link is a `+`; the file on disk gets the plain name.
        if let Some(name) = package.get("name").and_then(Value::as_str).filter(|n| !n.contains(['/', '\\'])) {
            rel.file = name.to_string();
        }
        rel.sha256 = package.get("checksum").and_then(Value::as_str).map(str::to_string);
        if lts {
            rel.tags.push(String::from("LTS"));
        }
        out.push(rel);
    }
    out
}

pub fn curl_text(url: &str) -> Option<String> {
    let out = super::platform::run_hidden(Command::new("curl").args(["-fsSL", "--max-time", "40", "-A", "glint", url]))
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status.success().then(|| String::from_utf8(out.stdout).ok()).flatten()
}

/// The full version list of `kind` from its source. Network; run on a worker thread.
pub fn fetch_index(kind: Kind) -> Result<Vec<Release>, String> {
    let engine = engines::get(kind);
    let source = engine.source().ok_or_else(|| format!("{} is not available on this OS yet", engine.label))?;
    let get = |url: &str| curl_text(url).ok_or_else(|| format!("Could not read {url}"));
    let list = match source.index {
        Index::None => return Err(format!("{} has no version index; type a version or install from a file", engine.label)),
        Index::PhpWindows => {
            let current = get("https://windows.php.net/downloads/releases/releases.json").map(|t| php_from_releases_json(&t));
            let archives = get("https://windows.php.net/downloads/releases/archives/").map(|t| php_archives(&t));
            if current.is_err() && archives.is_err() {
                return Err(current.err().unwrap_or_default());
            }
            let mut list = current.unwrap_or_default();
            for rel in archives.unwrap_or_default() {
                if !list.iter().any(|r| r.version == rel.version) {
                    list.push(rel);
                }
            }
            list
        }
        Index::Github { repo, .. } => {
            let api = curl_text(&format!("https://api.github.com/repos/{repo}/releases?per_page=100")).map(|t| github_releases(&t, kind));
            match api.filter(|list| !list.is_empty()) {
                Some(list) => list,
                // The unauthenticated API allows 60 calls an hour; the feed has no such limit.
                None => github_atom(&get(&format!("{}/releases.atom", engines::github(repo)))?, kind),
            }
        }
        Index::Node { files } => node_dist(&get("https://nodejs.org/dist/index.json")?, kind, files),
        Index::Scan { url, prefix, suffix, must } => from_scan(kind, source, &get(url)?, prefix, suffix, must),
        Index::Mariadb { file_suffix } => {
            let base = "https://downloads.mariadb.org/rest-api/mariadb/";
            let mut list = Vec::new();
            for (major, tags) in mariadb_majors(&get(base)?) {
                if let Some(text) = curl_text(&format!("{base}{major}/")) {
                    list.extend(mariadb_releases(&text, kind, file_suffix, &tags));
                }
            }
            list
        }
        Index::Go { os, arch } => go_dl(&get("https://go.dev/dl/?mode=json&include=all")?, kind, os, arch),
        Index::JsonList { url, key } => json_list(&get(url)?, kind, key),
        Index::Flutter { url, arch } => flutter_releases(&get(url)?, kind, arch),
        Index::Temurin { os, arch } => {
            let api = "https://api.adoptium.net/v3";
            let (features, lts) = temurin_features(&get(&format!("{api}/info/available_releases"))?);
            let mut list = Vec::new();
            for feature in features {
                let url = format!("{api}/assets/feature_releases/{feature}/ga?os={os}&architecture={arch}&image_type=jdk&vendor=eclipse&page_size=50");
                if let Some(text) = curl_text(&url) {
                    list.extend(temurin_releases(&text, kind, lts.contains(&feature)));
                }
            }
            list
        }
        Index::Rust => super::rust::index(&get("https://static.rust-lang.org/manifests.txt")?),
        Index::Zig { target } => zig_index(&get("https://ziglang.org/download/index.json")?, kind, target),
    };
    if list.is_empty() {
        return Err(format!("The {} index lists no build for this machine", engine.label));
    }
    Ok(list)
}

/// Kind and version from a downloaded archive's file name, e.g. `mysql-8.4.3-winx64.zip`.
pub fn guess_file(name: &str) -> Option<(Kind, String)> {
    let lower = name.to_ascii_lowercase();
    if let Some(engine) = ENGINES.iter().find(|e| !e.versioned && e.single.eq_ignore_ascii_case(&lower)) {
        return Some((engine.kind, String::from("local")));
    }
    for engine in ENGINES {
        for (prefix, ext) in engine.files {
            let Some(rest) = lower.strip_prefix(prefix) else { continue };
            if !ext_matches(&lower, ext) {
                continue;
            }
            let version: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
            let version = version.trim_end_matches('.');
            if valid_version(version) {
                return Some((engine.kind, version.to_string()));
            }
        }
    }
    None
}

/// The engine of a file whose name carries no version (`frankenphp-windows-x86_64.zip`,
/// `frankenphp-linux-x86_64`): the "install from file" form starts on it and asks the version.
pub fn guess_kind(name: &str) -> Option<Kind> {
    let lower = name.to_ascii_lowercase();
    ENGINES.iter().find(|e| e.files.iter().any(|(prefix, ext)| lower.starts_with(prefix) && (ext_matches(&lower, ext) || !lower.contains('.')))).map(|e| e.kind)
}

/// The table lists the Windows extension; the same engine ships as `.tar.gz`/`.tar.xz`/
/// `.AppImage` on Linux and macOS, and mkcert as a bare `mkcert-v1.4.4-linux-amd64`.
fn ext_matches(lower: &str, ext: &str) -> bool {
    if lower.ends_with(ext) {
        return true;
    }
    match ext {
        ".zip" => [".tar.gz", ".tgz", ".tar.xz", ".appimage"].iter().any(|e| lower.ends_with(e)),
        ".exe" => ["-amd64", "-arm64", "-x86_64", "-aarch64"].iter().any(|e| lower.ends_with(e)),
        _ => false,
    }
}

/// Versions become directory names: digits and dots only, starting with a digit.
pub fn valid_version(version: &str) -> bool {
    version.starts_with(|c: char| c.is_ascii_digit())
        && version.chars().all(|c| c.is_ascii_digit() || c == '.')
        && !version.contains("..")
        && !version.ends_with('.')
}

pub fn php_from_releases_json(text: &str) -> Vec<Release> {
    let Ok(root) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let Some(branches) = root.as_object() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (branch, build) in branches {
        let Some(build) = build.as_object() else { continue };
        let version = build
            .get("version")
            .and_then(Value::as_str)
            .unwrap_or(branch);
        for arch in [
            "nts-vs18-x64",
            "nts-vs17-x64",
            "nts-vs16-x64",
            "nts-vc15-x64",
        ] {
            let Some(zip) = build.get(arch).and_then(|a| a.get("zip")) else {
                continue;
            };
            let Some(path) = zip.get("path").and_then(Value::as_str) else {
                continue;
            };
            let mut rel = Release::new(Kind::Php, version, &format!("https://windows.php.net/downloads/releases/{path}"));
            rel.sha256 = zip.get("sha256").and_then(Value::as_str).map(str::to_string);
            out.push(rel.tagged("supported"));
            break;
        }
    }
    out
}

/// Later lists win per version; newest first within a kind, the newest tagged `latest`.
pub fn merged(builtin: Vec<Release>, live: Vec<Release>) -> Vec<Release> {
    let mut out: Vec<Release> = Vec::new();
    for rel in builtin.into_iter().chain(live) {
        match out
            .iter_mut()
            .find(|r| r.kind == rel.kind && r.version == rel.version)
        {
            Some(slot) => *slot = rel,
            None => out.push(rel),
        }
    }
    out.sort_by(|a, b| {
        a.kind
            .cmp(&b.kind)
            .then_with(|| version_cmp(&b.version, &a.version))
    });
    let mut seen: Vec<Kind> = Vec::new();
    for rel in &mut out {
        rel.tags.retain(|t| t != "latest");
        // A suffixed name (`stable-x86_64-pc-windows-gnu`) is a variant, never "latest".
        let pre = rel.version.contains('-') || rel.tags.iter().any(|t| t == "prerelease" || t == "RC" || t == "Alpha" || t == "Beta");
        if !pre && !seen.contains(&rel.kind) {
            seen.push(rel.kind);
            rel.tags.insert(0, String::from("latest"));
        }
    }
    out
}

pub fn version_cmp(a: &str, b: &str) -> Ordering {
    let mut left = a.split('.');
    let mut right = b.split('.');
    loop {
        match (left.next(), right.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) => {
                let ord = match (x.parse::<u64>(), y.parse::<u64>()) {
                    (Ok(x), Ok(y)) => x.cmp(&y),
                    _ => x.cmp(y),
                };
                if ord != Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

/// Seconds since the Unix epoch.
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Indexes older than this are fetched again when a picker opens.
pub const CACHE_TTL: u64 = 24 * 60 * 60;

pub fn cache_text(at: u64, releases: &[Release]) -> String {
    let list: Vec<Value> = releases
        .iter()
        .map(|r| json!({"v": r.version, "url": r.url, "file": r.file, "sha256": r.sha256, "mirrors": r.mirrors, "tags": r.tags}))
        .collect();
    json!({"at": at, "releases": list}).to_string()
}

pub fn cache_parse(text: &str, kind: Kind) -> Option<(u64, Vec<Release>)> {
    let root: Value = serde_json::from_str(text).ok()?;
    let at = root.get("at")?.as_u64()?;
    let strings = |v: Option<&Value>| -> Vec<String> {
        v.and_then(Value::as_array)
            .map(|list| list.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default()
    };
    let mut out = Vec::new();
    for item in root.get("releases")?.as_array()? {
        let version = item.get("v")?.as_str()?;
        let url = item.get("url")?.as_str()?;
        // The file name becomes a path: never trust a cached one with separators.
        let file = item.get("file").and_then(Value::as_str).filter(|f| !f.contains(['/', '\\']) && !f.is_empty());
        let valid = if kind == Kind::Rust { super::rust::valid(version) } else { valid_version(version) };
        if !valid || !url.starts_with("https://") {
            continue;
        }
        let mut rel = Release::new(kind, version, url);
        if let Some(file) = file {
            rel.file = file.to_string();
        }
        rel.sha256 = item.get("sha256").and_then(Value::as_str).map(str::to_string);
        rel.mirrors = strings(item.get("mirrors")).into_iter().filter(|m| m.starts_with("https://")).collect();
        rel.tags = strings(item.get("tags"));
        out.push(rel);
    }
    Some((at, out))
}

pub fn load_cache(path: &Path, kind: Kind) -> Option<(u64, Vec<Release>)> {
    cache_parse(&std::fs::read_to_string(path).ok()?, kind)
}

pub fn save_cache(path: &Path, releases: &[Release]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Could not create {}: {e}", parent.display()))?;
    }
    std::fs::write(path, cache_text(now(), releases)).map_err(|e| format!("Could not write {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_php_json() {
        let fixture = r#"{
            "8.3": {
                "version": "8.3.32",
                "source": {
                    "path": "php-8.3.32-src.zip",
                    "sha256": "ee56",
                    "size": 1
                },
                "ts-vs16-x64": {
                    "zip": {
                        "path": "php-8.3.32-Win32-vs16-x64.zip",
                        "sha256": "cd34",
                        "size": 1
                    }
                },
                "nts-vs16-x64": {
                    "zip": {
                        "path": "php-8.3.32-nts-Win32-vs16-x64.zip",
                        "sha256": "ab12",
                        "size": 1
                    }
                }
            },
            "7.4": {
                "version": "7.4.33",
                "nts-vc15-x64": {
                    "zip": {
                        "path": "php-7.4.33-nts-Win32-vc15-x64.zip",
                        "sha256": "ff00",
                        "size": 1
                    }
                }
            }
        }"#;
        let releases = php_from_releases_json(fixture);
        assert_eq!(releases.len(), 2);
        let php83 = releases.iter().find(|r| r.version == "8.3.32").unwrap();
        assert_eq!(
            php83.url,
            "https://windows.php.net/downloads/releases/php-8.3.32-nts-Win32-vs16-x64.zip"
        );
        assert_eq!(php83.sha256.as_deref(), Some("ab12"));
        let php74 = releases.iter().find(|r| r.version == "7.4.33").unwrap();
        assert!(php74.url.ends_with("php-7.4.33-nts-Win32-vc15-x64.zip"));
    }

    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    fn parses_dbx_latest() {
        let fixture = r#"{"tag_name":"v0.6.80","assets":[
            {"name":"DBX_0.6.80_arm64-portable.zip","browser_download_url":"https://x/arm.zip","digest":"sha256:aa"},
            {"name":"DBX_0.6.80_x64-portable.zip","browser_download_url":"https://x/x64.zip","digest":"sha256:bb"}]}"#;
        let rel = github_latest(fixture, Kind::Dbx);
        assert_eq!(rel.len(), 1);
        assert_eq!(rel[0].kind, Kind::Dbx);
        assert_eq!(rel[0].version, "0.6.80");
        assert_eq!(rel[0].url, "https://x/x64.zip");
        assert_eq!(rel[0].sha256.as_deref(), Some("bb"));
        assert!(github_latest("{}", Kind::Dbx).is_empty());
        let hurl = r#"{"tag_name":"8.1.0","assets":[{"name":"hurl-8.1.0-x86_64-pc-windows-msvc.zip","browser_download_url":"https://x/h.zip","digest":"sha256:cc"}]}"#;
        assert_eq!(github_latest(hurl, Kind::Hurl)[0].version, "8.1.0");
    }

    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    fn github_lists() {
        let api = r#"[{"tag_name":"v1.35.0-rc1","prerelease":true,"assets":[]},
            {"tag_name":"v1.34.1","prerelease":false,"assets":[{"name":"mailpit-windows-amd64.zip","browser_download_url":"https://x/m.zip","digest":"sha256:dd"}]},
            {"tag_name":"v1.0.0","assets":[{"name":"mailpit-linux-amd64.tar.gz","browser_download_url":"https://x/l"}]}]"#;
        let list = github_releases(api, Kind::Mailpit);
        assert_eq!(list.len(), 1, "{list:?}");
        assert_eq!((list[0].version.as_str(), list[0].sha256.as_deref()), ("1.34.1", Some("dd")));
        let atom = r#"<link href="https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5"/><id>x</id>
            <link href="https://github.com/oven-sh/bun/releases/tag/bun-v1.4.4"/><link href="https://github.com/oven-sh/bun/releases/tag/canary"/>"#;
        let list = github_atom(atom, Kind::Bun);
        assert_eq!(list.iter().map(|r| r.version.as_str()).collect::<Vec<_>>(), ["1.4.5", "1.4.4"]);
        assert_eq!(list[0].url, "https://github.com/oven-sh/bun/releases/download/bun-v1.4.5/bun-windows-x64.zip");
        assert_eq!(tag_version("{v}_mingw_libressl", "1.6.8_mingw_libressl").as_deref(), Some("1.6.8"));
    }

    /// Trimmed from the live `ziglang.org/download/index.json` (2026-12-02).
    #[test]
    fn parses_zig_index() {
        let index = r#"{
            "master": {"version": "0.18.0-dev.1373+7d78b5fb5", "x86_64-windows": {"tarball": "https://ziglang.org/builds/zig-x86_64-windows-0.18.0-dev.1373+7d78b5fb5.zip", "shasum": "b5e52f0f154157d546ff111f9256571d9c206313ce9eaceae0be87d9eeebcf31", "size": "103277651"}},
            "0.17.1": {"date": "2026-11-02",
                "x86_64-windows": {"tarball": "https://ziglang.org/download/0.17.1/zig-x86_64-windows-0.17.1.zip", "shasum": "b03f477a1943673e02aca0f570e8030dffd536ce1f45cbc4d3326ec31159562e", "size": "100343666"},
                "aarch64-linux": {"tarball": "https://ziglang.org/download/0.17.1/zig-aarch64-linux-0.17.1.tar.xz", "shasum": "a1546d5646eb184437918d6635ca6b762a0e889eac09cef720ee7a1ed3fe7795", "size": "52977364"},
                "aarch64-macos": {"tarball": "https://ziglang.org/download/0.17.1/zig-aarch64-macos-0.17.1.tar.xz", "shasum": "75f1bc7a1e9852f17ec9a0c1895f767c4ec56d46bc8a834920eece1d0359dd8d", "size": "54001240"}},
            "0.13.0": {"date": "2024-06-07",
                "x86_64-windows": {"tarball": "https://ziglang.org/download/0.13.0/zig-windows-x86_64-0.13.0.zip", "shasum": "d859994725ef9402381e557c60bb57497215682e355204d754ee3df75ee3c158", "size": "79163968"}}
        }"#;
        let list = zig_index(index, Kind::Zig, "x86_64-windows");
        let got: Vec<(&str, &str, &str, Option<&str>)> = list.iter().map(|r| (r.version.as_str(), r.url.as_str(), r.file.as_str(), r.sha256.as_deref())).collect();
        assert_eq!(
            got,
            [
                ("0.13.0", "https://ziglang.org/download/0.13.0/zig-windows-x86_64-0.13.0.zip", "zig-windows-x86_64-0.13.0.zip", Some("d859994725ef9402381e557c60bb57497215682e355204d754ee3df75ee3c158")),
                ("0.17.1", "https://ziglang.org/download/0.17.1/zig-x86_64-windows-0.17.1.zip", "zig-x86_64-windows-0.17.1.zip", Some("b03f477a1943673e02aca0f570e8030dffd536ce1f45cbc4d3326ec31159562e")),
            ]
        );
        let mac = zig_index(index, Kind::Zig, "aarch64-macos");
        assert_eq!((mac.len(), mac[0].file.as_str()), (1, "zig-aarch64-macos-0.17.1.tar.xz"));
        assert!(zig_index(index, Kind::Zig, "x86_64-linux").is_empty());
        assert!(zig_index("[]", Kind::Zig, "x86_64-windows").is_empty());
        // The table's pattern matches what the index lists for every current target.
        for (os, arch, target) in [("windows", "x86_64", "x86_64-windows"), ("linux", "aarch64", "aarch64-linux"), ("macos", "aarch64", "aarch64-macos")] {
            let source = engines::get(Kind::Zig).source_for(os, arch).unwrap();
            assert!(matches!(source.index, Index::Zig { target: t } if t == target), "{os} {arch}");
            let listed = zig_index(index, Kind::Zig, target).into_iter().find(|r| r.version == "0.17.1").unwrap();
            assert_eq!(expand(source.url, "0.17.1", None, None).as_deref(), Some(listed.url.as_str()), "{os} {arch}");
        }
    }

    /// The uv and pnpm assets of this machine, picked from trimmed live GitHub API answers
    /// (2026-12-02) with their real digests; `.sha256` side files, pnpm 10's bare binaries and
    /// `pnpr@` tags never match.
    #[test]
    fn picks_uv_and_pnpm_assets() {
        let asset = |name: &str, digest: &str| format!(r#"{{"name":"{name}","browser_download_url":"https://dl/{name}","digest":"sha256:{digest}"}}"#);
        let uv_assets = [
            ("uv-x86_64-pc-windows-msvc.zip", "12c4aa5774d2924cbc8b9b7a6b351951f9dfc5d7f11995742ed558434114bd1d"),
            ("uv-x86_64-pc-windows-msvc.zip.sha256", "f64c14a4fc791e50d0b11186b0b9e8d743c35ceeed3943f5dacd43c7c20f928f"),
            ("uv-x86_64-unknown-linux-gnu.tar.gz", "0bc2e0afabc7791518b20545e54bc5dec8c401b4063ce4b5060133a73210f8ee"),
            ("uv-x86_64-unknown-linux-musl.tar.gz", "00"),
            ("uv-aarch64-unknown-linux-gnu.tar.gz", "33566e9a9736a658745e843cae59e9d749c46b370ec1a96394a1bbae4cfc64bc"),
            ("uv-x86_64-apple-darwin.tar.gz", "ed4e96c5b2c69dc1d3f0866ad5e3b659eeb6bd3e0f2dcf60b7c7d8fa39e77e72"),
            ("uv-aarch64-apple-darwin.tar.gz", "d905e1a64548255c3ed1235fc933e5f7d0d5b7351d2b458c715d47577fe1412c"),
        ];
        let pnpm12 = [
            ("pnpm-win32-x64.zip", "a69c7aad32dd39eef8f1dbb0cc06d81d12e58cd77ba9aae8f2f45ebd8895bd7d"),
            ("pnpm-linux-x64.tar.gz", "1b27412c9d86763b5722a6e563c34f894e9ddcfa8f613d8778a476633b4e4402"),
            ("pnpm-linux-x64-musl.tar.gz", "69a290bc5f10574bac61086b969c902f73d979c6a1d81070600ba95408cabbe8"),
            ("pnpm-linux-arm64.tar.gz", "321767eb7939c3d09577fed77d1c0c1b0802b690000f301382ea0b9297e01c2e"),
            ("pnpm-darwin-x64.tar.gz", "8d224eb669a321628a167a4dc0dcacbf25d3aea446b67683f8340aa7858e8805"),
            ("pnpm-darwin-arm64.tar.gz", "3b71a8a0cf3f1bdb8d65c2d06bf54575201ee4a62b7ec568e874af5c31022760"),
        ];
        // 11.x has no Intel Mac build.
        let pnpm11 = [
            ("pnpm-win32-x64.zip", "28abb473cc61e792fc1491c3211d42cba077e066ece41cb1ce49dff2022aecdf"),
            ("pnpm-linux-x64.tar.gz", "e12858b72d12a92aa1a221dc5e698bcace14cbad6e04853e8e561fc382f1ad7e"),
            ("pnpm-linux-arm64.tar.gz", "2412eb5738ebde48330a2bd063822052cf75d039619c330e64561156aa72fe2e"),
            ("pnpm-darwin-arm64.tar.gz", "f324470804cc78c5ca1d75befdd7167845df1fa6832e7d4fbaaf6296882f218e"),
        ];
        let pnpm10 = [("pnpm-win-x64.exe", "e0af8d34dd5319f7e9a6c9838779e7e85caf9cfdedf99a7a4106aa1fdcf16d5c"), ("pnpm-linux-x64", "3ec79240658f0ee4e8977f21ee2c598c7a8b8d06b86dc564f2ec6cb099fd8ac2")];
        let list = |assets: &[(&str, &str)]| assets.iter().map(|(n, d)| asset(n, d)).collect::<Vec<_>>().join(",");
        let release = |tag: &str, pre: bool, assets: &[(&str, &str)]| format!(r#"{{"tag_name":"{tag}","prerelease":{pre},"assets":[{}]}}"#, list(assets));
        let uv = format!("[{}]", release("0.13.12", false, &uv_assets));
        let pnpm = format!(
            "[{},{},{},{}]",
            release("v12.26.0", false, &pnpm12),
            release("pnpr@0.1.0-alpha.22", true, &[("pnpr-win32-x64.zip", "11")]),
            release("v11.29.0", false, &pnpm11),
            release("v10.34.9", false, &pnpm10)
        );
        let digest = |assets: &[(&str, &str)], file: &str| assets.iter().find(|(n, _)| *n == file).map(|(_, d)| d.to_string());
        let machine = (std::env::consts::OS, std::env::consts::ARCH);
        let (uv_file, pnpm_file) = match machine {
            ("windows", "x86_64") => ("uv-x86_64-pc-windows-msvc.zip", "pnpm-win32-x64.zip"),
            ("linux", "x86_64") => ("uv-x86_64-unknown-linux-gnu.tar.gz", "pnpm-linux-x64.tar.gz"),
            ("linux", "aarch64") => ("uv-aarch64-unknown-linux-gnu.tar.gz", "pnpm-linux-arm64.tar.gz"),
            ("macos", "x86_64") => ("uv-x86_64-apple-darwin.tar.gz", "pnpm-darwin-x64.tar.gz"),
            ("macos", "aarch64") => ("uv-aarch64-apple-darwin.tar.gz", "pnpm-darwin-arm64.tar.gz"),
            _ => return,
        };
        let got = github_releases(&uv, Kind::Uv);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!((got[0].version.as_str(), got[0].file.as_str(), got[0].url.clone()), ("0.13.12", uv_file, format!("https://dl/{uv_file}")));
        assert_eq!(got[0].sha256, digest(&uv_assets, uv_file));
        let got = github_releases(&pnpm, Kind::Pnpm);
        let versions: Vec<&str> = got.iter().map(|r| r.version.as_str()).collect();
        assert_eq!(versions, if machine == ("macos", "x86_64") { vec!["12.26.0"] } else { vec!["12.26.0", "11.29.0"] });
        assert_eq!((got[0].file.as_str(), got[0].sha256.clone()), (pnpm_file, digest(&pnpm12, pnpm_file)));
        if let Some(old) = got.get(1) {
            assert_eq!(old.sha256, digest(&pnpm11, pnpm_file));
        }
    }

    #[test]
    fn scans_listings() {
        let nginx = r#"<a href="nginx-1.30.8.zip">x</a><a href="nginx-1.30.8.zip.asc">x</a><a href="nginx-1.31.10.zip">y</a><a href="nginx-1.31.10.tar.gz">"#;
        let found = scan(nginx, "nginx-", ".zip\"", "");
        assert_eq!(found, vec![("1.30.8".to_string(), "1.30.8".to_string()), ("1.31.10".to_string(), "1.31.10".to_string())]);
        let pg = "postgresql-18.7-2-windows-x64-binaries.zip postgresql-9.2.24-1-windows-x64-binaries.zip postgresql-18.7-2-osx-binaries.zip";
        assert_eq!(scan(pg, "postgresql-", "-windows-x64-binaries.zip", "")[0], ("18.7".to_string(), "18.7-2".to_string()));
        let php = r#"<A HREF="/x/php-7.4.33-Win32-vc15-x64.zip">a</A><A HREF="/x/php-7.4.33-nts-Win32-vc15-x64.zip">b</A>
            <A HREF="/x/php-5.6.40-nts-Win32-VC11-x64.zip">c</A><A HREF="/x/php-7.4.33-nts-Win32-vc15-x86.zip">d</A>"#;
        let list = php_archives(php);
        assert_eq!(list.len(), 2, "{list:?}");
        assert_eq!(list[0].url, "https://windows.php.net/downloads/releases/archives/php-7.4.33-nts-Win32-vc15-x64.zip");
        assert_eq!(list[1].file, "php-5.6.40-nts-Win32-VC11-x64.zip");
        assert!(list[0].tags.contains(&"archive".to_string()));
        let sums = "aa  cpython-3.15.3+20261215-x86_64-unknown-linux-gnu-install_only_stripped.tar.gz\nbb  cpython-3.16.0a3+20261215-x86_64-unknown-linux-gnu-install_only_stripped.tar.gz\ncc  cpython-3.15.3+20261215-x86_64_v2-unknown-linux-gnu-install_only_stripped.tar.gz\n";
        let found = scan(sums, "cpython-", "-x86_64-unknown-linux-gnu-install_only_stripped.tar.gz", "+");
        assert_eq!(found, vec![("3.15.3".to_string(), "3.15.3+20261215".to_string())], "no alpha, no x86_64_v2");
        assert_eq!(expand("d/{m+}/cpython-{m}.tar.gz", "3.15.3", None, Some("3.15.3+20261215")).as_deref(), Some("d/20261215/cpython-3.15.3+20261215.tar.gz"));
    }

    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    fn parses_indexes() {
        let node = r#"[{"version":"v27.0.0-alpha.1","files":["win-x64-zip"],"lts":false,"security":false},
            {"version":"v26.14.0","files":["linux-x64","win-x64-zip"],"lts":"Lithium","security":true},
            {"version":"v0.10.0","files":["src"],"lts":false}]"#;
        let list = node_dist(node, Kind::Node, "win-x64-zip");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].url, "https://nodejs.org/dist/v26.14.0/node-v26.14.0-win-x64.zip");
        assert_eq!(list[0].tags, ["LTS Lithium", "security"]);

        let majors = r#"{"major_releases":[{"release_id":"13.2","release_status":"RC","release_support_type":"Rolling","release_eol_date":null},
            {"release_id":"11.8","release_status":"Stable","release_support_type":"Long Term Support","release_eol_date":"2028-06-04"}]}"#;
        let majors = mariadb_majors(majors);
        assert_eq!(majors[0], ("13.2".to_string(), vec!["RC".to_string()]));
        assert_eq!(majors[1].1, ["LTS", "until 2028-06-04"]);
        let releases = r#"{"releases":{"11.8.10":{"files":[{"file_name":"mariadb-11.8.10.tar.gz","checksum":{"sha256sum":"aa"}},
            {"file_name":"mariadb-11.8.10-winx64.zip","checksum":{"sha256sum":"bb"}}]},"11.8.9":{"files":[]}}}"#;
        let list = mariadb_releases(releases, Kind::Mariadb, "-winx64.zip", &majors[1].1);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].url, "https://downloads.mariadb.org/rest-api/mariadb/11.8.10/mariadb-11.8.10-winx64.zip");
        assert_eq!(list[0].mirrors, ["https://archive.mariadb.org/mariadb-11.8.10/winx64-packages/mariadb-11.8.10-winx64.zip"]);
        assert_eq!((list[0].sha256.as_deref(), list[0].tags.len()), (Some("bb"), 2));

        let go = r#"[{"version":"go1.27.4","stable":true,"files":[{"filename":"go1.27.4.src.tar.gz","os":"","arch":"","kind":"source","sha256":"s"},
            {"filename":"go1.27.4.windows-amd64.zip","os":"windows","arch":"amd64","kind":"archive","sha256":"z"},
            {"filename":"go1.27.4.windows-amd64.msi","os":"windows","arch":"amd64","kind":"installer","sha256":"m"}]}]"#;
        let list = go_dl(go, Kind::Go, "windows", "amd64");
        assert_eq!((list[0].url.as_str(), list[0].sha256.as_deref()), ("https://go.dev/dl/go1.27.4.windows-amd64.zip", Some("z")));

        let list = json_list(r#"{"versions":["3.15.0-rc1","3.15.2"]}"#, Kind::Python, "versions");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].file, "python.3.15.2.nupkg");
    }

    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    fn typed_versions() {
        let rel = typed(Kind::Mysql, "8.0.40").unwrap();
        assert_eq!(rel.url, "https://cdn.mysql.com/Downloads/MySQL-8.0/mysql-8.0.40-winx64.zip");
        assert_eq!(rel.mirrors, ["https://cdn.mysql.com/archives/mysql-8.0/mysql-8.0.40-winx64.zip"]);
        assert_eq!(typed(Kind::Nginx, "1.26.3").unwrap().tags, ["stable"]);
        assert!(typed(Kind::Nginx, "1.26/../x").is_none());
        assert!(typed(Kind::Apache, "2.4.71").is_none(), "Apache Lounge names carry a build date");
        assert!(typed(Kind::Postgres, "18.7").is_none(), "EDB names carry a build number");
        assert!(accepts_typed(Kind::Node) && !accepts_typed(Kind::Php));
        assert_eq!(expand("a/{v}/{mm}/{m}", "8.4.3", None, Some("x")).as_deref(), Some("a/8.4.3/8.4/x"));
        assert_eq!(expand("a/{tag}", "1.0", None, None), None);
    }

    #[test]
    fn guesses_file_names() {
        let g = |n: &str| guess_file(n).map(|(k, v)| (k, v));
        assert_eq!(g("php-8.4.1-nts-Win32-vs17-x64.zip"), Some((Kind::Php, "8.4.1".into())));
        assert_eq!(g("httpd-2.4.62-240904-win64-VS17.zip"), Some((Kind::Apache, "2.4.62".into())));
        assert_eq!(g("mysql-8.4.3-winx64.zip"), Some((Kind::Mysql, "8.4.3".into())));
        assert_eq!(g("DBX_0.6.76_x64-portable.zip"), Some((Kind::Dbx, "0.6.76".into())));
        assert_eq!(g("composer.phar"), Some((Kind::Composer, "local".into())));
        assert_eq!(g("mkcert-v1.4.4-windows-amd64.exe"), Some((Kind::Mkcert, "1.4.4".into())));
        assert_eq!(g("hurl-8.1.0-x86_64-pc-windows-msvc.zip"), Some((Kind::Hurl, "8.1.0".into())));
        assert_eq!(g("php-8.4.23-fpm-linux-x86_64.tar.gz"), Some((Kind::Php, "8.4.23".into())));
        assert_eq!(g("mysql-8.4.13.1-linux-glibc2.28-x86_64-minimal.tar.xz"), Some((Kind::Mysql, "8.4.13.1".into())));
        assert_eq!(g("mkcert-v1.4.4-linux-amd64"), Some((Kind::Mkcert, "1.4.4".into())));
        assert_eq!(g("mkcert-v1.4.4-darwin-arm64"), Some((Kind::Mkcert, "1.4.4".into())));
        assert_eq!(g("hurl-8.1.0-aarch64-apple-darwin.tar.gz"), Some((Kind::Hurl, "8.1.0".into())));
        assert_eq!(g("DBX_0.6.76_amd64.AppImage"), Some((Kind::Dbx, "0.6.76".into())));
        assert_eq!(g("mysql-8.4.3-winx64.msi"), None);
        assert_eq!(g("php-..-x.zip"), None);
        assert_eq!(g("notes.zip"), None);
        assert!(!valid_version("8.4/../x") && !valid_version("") && valid_version("10.11.2"));
    }

    #[test]
    fn guesses_wave_two_names() {
        let g = |n: &str| guess_file(n).map(|(k, v)| (k, v));
        assert_eq!(g("nginx-1.30.8.zip"), Some((Kind::Nginx, "1.30.8".into())));
        assert_eq!(g("mariadb-11.8.10-winx64.zip"), Some((Kind::Mariadb, "11.8.10".into())));
        assert_eq!(g("Redis-8.12.0-Windows-x64-msys2.zip"), Some((Kind::Redis, "8.12.0".into())));
        assert_eq!(g("memcached-1.6.8-win64-mingw.zip"), Some((Kind::Memcached, "1.6.8".into())));
        assert_eq!(g("node-v26.14.0-win-x64.zip"), Some((Kind::Node, "26.14.0".into())));
        assert_eq!(g("postgresql-18.7-2-windows-x64-binaries.zip"), Some((Kind::Postgres, "18.7".into())));
        assert_eq!(g("mongodb-windows-x86_64-8.0.38.zip"), Some((Kind::Mongo, "8.0.38".into())));
        assert_eq!(g("python.3.15.2.nupkg"), Some((Kind::Python, "3.15.2".into())));
        assert_eq!(g("go1.27.4.windows-amd64.zip"), Some((Kind::Go, "1.27.4".into())));
        assert_eq!(g("caddy_2.11.9_windows_amd64.zip"), Some((Kind::Caddy, "2.11.9".into())));
        assert_eq!(g("adminer-6.3.1.php"), Some((Kind::Adminer, "6.3.1".into())));
        assert_eq!(g("flutter_windows_3.50.1-stable.zip"), Some((Kind::Flutter, "3.50.1".into())));
        assert_eq!(g("commandlinetools-win-15859902_latest.zip"), Some((Kind::AndroidTools, "15859902".into())));
        assert_eq!(g("platform-tools_r37.0.3-win.zip"), Some((Kind::PlatformTools, "37.0.3".into())));
        assert_eq!(g("roadrunner-3.3.1-windows-amd64.zip"), Some((Kind::Roadrunner, "3.3.1".into())));
        assert_eq!(g("roadrunner-3.3.1-darwin-arm64.tar.gz"), Some((Kind::Roadrunner, "3.3.1".into())));
        assert_eq!(g("postgresql-18.7.0-x86_64-unknown-linux-gnu.tar.gz"), Some((Kind::Postgres, "18.7.0".into())));
        assert_eq!(g("mongodb-linux-x86_64-ubuntu2204-8.0.40.tgz"), Some((Kind::Mongo, "8.0.40".into())));
        assert_eq!(g("mongodb-macos-arm64-8.0.40.tgz"), Some((Kind::Mongo, "8.0.40".into())));
        assert_eq!(g("cpython-3.15.3+20261215-aarch64-apple-darwin-install_only_stripped.tar.gz"), Some((Kind::Python, "3.15.3".into())));
        assert_eq!(g("flutter_linux_3.50.4-stable.tar.xz"), Some((Kind::Flutter, "3.50.4".into())));
        assert_eq!(g("flutter_macos_arm64_3.50.4-stable.zip"), Some((Kind::Flutter, "3.50.4".into())));
        assert_eq!(g("commandlinetools-mac_arm64-17093898_latest.zip"), Some((Kind::AndroidTools, "17093898".into())));
        // FrankenPHP's assets carry no version: the form opens on FrankenPHP and asks it.
        for name in ["frankenphp-windows-x86_64.zip", "frankenphp-linux-x86_64", "frankenphp-linux-aarch64-gnu", "frankenphp-mac-arm64"] {
            assert_eq!(g(name), None, "{name}");
            assert_eq!(guess_kind(name), Some(Kind::Frankenphp), "{name}");
        }
        assert_eq!(guess_kind("frankenphp-windows-x86_64.msi"), None);
        // No version in the name: the form asks for the engine and version.
        assert_eq!(g("mailpit-windows-amd64.zip"), None);
        assert_eq!(g("google-chrome.zip"), None);
        assert_eq!(g("node-v26.14.0-win-x64.msi"), None);
    }

    #[test]
    fn parses_sdk_indexes() {
        let flutter = r#"{"base_url":"https://storage.googleapis.com/flutter_infra_release/releases","releases":[
            {"channel":"stable","version":"3.50.1","dart_sdk_version":"3.14.0","archive":"stable/windows/flutter_windows_3.50.1-stable.zip","sha256":"aa"},
            {"channel":"beta","version":"3.51.0-0.2.pre","dart_sdk_version":"3.15.0 (build 3.15.0-118.1.beta)","archive":"beta/windows/x.zip","sha256":"bb"},
            {"channel":"stable","version":"v1.12.13","archive":"stable/windows/flutter_windows_v1.12.13-stable.zip","sha256":"cc"},
            {"channel":"stable","version":"3.50.1","archive":"stable/windows/dup.zip","sha256":"dd"}]}"#;
        let list = flutter_releases(flutter, Kind::Flutter, "x64");
        assert_eq!(list.iter().map(|r| r.version.as_str()).collect::<Vec<_>>(), ["3.50.1", "1.12.13"]);
        assert_eq!(list[0].url, "https://storage.googleapis.com/flutter_infra_release/releases/stable/windows/flutter_windows_3.50.1-stable.zip");
        assert_eq!((list[0].sha256.as_deref(), list[0].tags.as_slice()), (Some("aa"), &["stable".to_string(), "Dart 3.14.0".to_string()][..]));
        // releases_macos.json lists the Intel and the Apple silicon archive of every version.
        let mac = r#"{"base_url":"https://x","releases":[
            {"channel":"stable","version":"3.50.4","dart_sdk_arch":"x64","archive":"stable/macos/flutter_macos_3.50.4-stable.zip","sha256":"aa"},
            {"channel":"stable","version":"3.50.4","dart_sdk_arch":"arm64","archive":"stable/macos/flutter_macos_arm64_3.50.4-stable.zip","sha256":"bb"}]}"#;
        assert_eq!(flutter_releases(mac, Kind::Flutter, "arm64").iter().map(|r| r.file.as_str()).collect::<Vec<_>>(), ["flutter_macos_arm64_3.50.4-stable.zip"]);
        assert_eq!(flutter_releases(mac, Kind::Flutter, "x64").iter().map(|r| r.file.as_str()).collect::<Vec<_>>(), ["flutter_macos_3.50.4-stable.zip"]);

        let (all, lts) = temurin_features(r#"{"available_lts_releases":[8,21],"available_releases":[8,21,27]}"#);
        assert_eq!((all, lts), (vec![8, 21, 27], vec![8, 21]));
        let jdk = r#"[{"binaries":[{"package":{"checksum":"m","link":"https://github.com/a/OpenJDK21U-jdk_x64_windows_hotspot_21.0.13.1_2.msi","name":"x.msi","size":1}},
            {"package":{"checksum":"z","link":"https://github.com/a/jdk-21.0.13.1%2B2/OpenJDK21U-jdk_x64_windows_hotspot_21.0.13.1_2.zip","name":"OpenJDK21U-jdk_x64_windows_hotspot_21.0.13.1_2.zip","size":205447663}}],
            "version_data":{"build":2,"major":21,"minor":0,"patch":1,"security":13}},
            {"binaries":[{"package":{"checksum":"y","link":"https://github.com/a/OpenJDK21U-jdk_x64_windows_hotspot_21.0.13_9.zip","name":"OpenJDK21U-jdk_x64_windows_hotspot_21.0.13_9.zip"}}],
            "version_data":{"build":9,"major":21,"minor":0,"security":13}}]"#;
        let list = temurin_releases(jdk, Kind::Jdk, true);
        assert_eq!(list.iter().map(|r| r.version.as_str()).collect::<Vec<_>>(), ["21.0.13.1", "21.0.13"]);
        assert_eq!((list[0].sha256.as_deref(), list[0].file.as_str()), (Some("z"), "OpenJDK21U-jdk_x64_windows_hotspot_21.0.13.1_2.zip"));
        assert!(list[0].url.contains("%2B2/") && list[0].tags == ["LTS"]);
        let linux = r#"[{"binaries":[{"package":{"checksum":"t","link":"https://github.com/a/OpenJDK21U-jdk_x64_linux_hotspot_21.0.13_9.tar.gz","name":"OpenJDK21U-jdk_x64_linux_hotspot_21.0.13_9.tar.gz"}}],
            "version_data":{"build":9,"major":21,"minor":0,"security":13}}]"#;
        assert_eq!(temurin_releases(linux, Kind::Jdk, false)[0].file, "OpenJDK21U-jdk_x64_linux_hotspot_21.0.13_9.tar.gz");

        let dart = r#"{"prefixes":["channels/stable/release/45692/","channels/stable/release/3.14.2/","channels/stable/release/latest/"]}"#;
        assert_eq!(scan(dart, "\"channels/stable/release/", "/\"", "."), vec![("3.14.2".to_string(), "3.14.2".to_string())]);
        let android = r#"<url>commandlinetools-win-15859902_latest.zip</url><url>platform-tools_r37.0.3-win.zip</url><url>platform-tools_r37.0.3-darwin.zip</url>"#;
        assert_eq!(scan(android, "commandlinetools-win-", "_latest.zip", "")[0].0, "15859902");
        assert_eq!(scan(android, "platform-tools_r", "-win.zip", "")[0].0, "37.0.3");
    }

    #[test]
    fn version_order() {
        assert_eq!(version_cmp("8.10.0", "8.9.1"), Ordering::Greater);
    }

    #[test]
    fn merge_tags_latest() {
        let a = Release::new(Kind::Nginx, "1.30.8", "https://x/a.zip");
        let b = Release::new(Kind::Nginx, "1.31.10", "https://x/b.zip").tagged("prerelease");
        let c = Release { sha256: Some("s".into()), ..Release::new(Kind::Nginx, "1.30.8", "https://y/a.zip") };
        let out = merged(vec![a], vec![b, c]);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].version, "1.31.10");
        assert_eq!((out[1].url.as_str(), out[1].tags.as_slice()), ("https://y/a.zip", &["latest".to_string()][..]));
    }

    #[test]
    fn cache_roundtrip() {
        let mut rel = Release::new(Kind::Node, "26.14.0", "https://nodejs.org/dist/v26.14.0/node-v26.14.0-win-x64.zip").tagged("LTS Lithium");
        rel.sha256 = Some("ab".into());
        rel.mirrors = vec!["https://m/x.zip".into()];
        let text = cache_text(1234, std::slice::from_ref(&rel));
        assert_eq!(cache_parse(&text, Kind::Node), Some((1234, vec![rel])));
        let bad = r#"{"at":1,"releases":[{"v":"1.0","url":"http://x/a.zip","file":"a.zip"},{"v":"../x","url":"https://x/a.zip"},
            {"v":"2.0","url":"https://x/b.zip","file":"..\\evil.zip"}]}"#;
        let (_, list) = cache_parse(bad, Kind::Node).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].file, "b.zip");
        assert!(cache_parse("not json", Kind::Node).is_none());
    }
}
