//! Rust through the official rustup, isolated in `<root>/apps/rust`: `rustup/` is RUSTUP_HOME
//! and `cargo/` CARGO_HOME. glint's "versions" are rustup toolchains; the active one is
//! `rustup default`. The user's own `~/.rustup`, `~/.cargo`, PATH and registry are never used.
//!
//! glint places the verified `rustup-init` binary itself (as `cargo/bin/rustup` plus its proxy
//! links) instead of running its self-install: on Windows that would also write
//! `HKCU\...\Uninstall\Rustup` whatever `--no-modify-path` says.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;

use super::catalog::{self, Release};
use super::engines;
use super::fetch::{self, Cancel, JobMsg};
use super::paths::{EnvPaths, Kind};
use super::platform::{self, run_hidden};

/// Links with its own MinGW pieces: no Visual Studio needed.
pub const GNU: &str = "stable-x86_64-pc-windows-gnu";

/// The rustup host glint runs on.
pub const HOST: &str = if cfg!(all(windows, target_arch = "aarch64")) {
    "aarch64-pc-windows-msvc"
} else if cfg!(windows) {
    "x86_64-pc-windows-msvc"
} else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
    "aarch64-apple-darwin"
} else if cfg!(target_os = "macos") {
    "x86_64-apple-darwin"
} else if cfg!(target_arch = "aarch64") {
    "aarch64-unknown-linux-gnu"
} else {
    "x86_64-unknown-linux-gnu"
};

/// The names rustup answers to (it dispatches on its own file name), as its self-install links them.
const PROXIES: [&str; 12] =
    ["cargo", "rustc", "rustdoc", "rustfmt", "cargo-fmt", "cargo-clippy", "clippy-driver", "cargo-miri", "rust-analyzer", "rust-gdb", "rust-gdbgui", "rust-lldb"];

/// A toolchain name glint passes to rustup: a channel or release, optionally the GNU variant.
pub fn valid(name: &str) -> bool {
    let base = name.strip_suffix("-x86_64-pc-windows-gnu").unwrap_or(name);
    ["stable", "beta", "nightly"].contains(&base) || catalog::valid_version(base)
}

fn dir(paths: &EnvPaths) -> PathBuf {
    paths.app_dir(Kind::Rust, "")
}

/// A program of the isolated install (`rustup`, `rustc`, `cargo`) with its two homes set.
pub fn command(paths: &EnvPaths, tool: &str) -> Command {
    let dir = dir(paths);
    let mut cmd = Command::new(engines::resolve(&dir, &format!("cargo/bin/{tool}")));
    run_hidden(&mut cmd)
        .envs(super::shims::env_of(Kind::Rust, &dir))
        // Set when glint itself was started by a rustup proxy (`cargo run`); it would beat the default.
        .env_remove("RUSTUP_TOOLCHAIN")
        .stdin(Stdio::null());
    cmd
}

/// Runs a quick rustup command (no download) and returns its output.
fn quick(paths: &EnvPaths, tool: &str, args: &[&str]) -> Result<String, String> {
    let out = command(paths, tool).args(args).output().map_err(|e| format!("Could not run {tool}: {e}"))?;
    if !out.status.success() {
        return Err(format!("{tool} {} failed: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// `stable-x86_64-pc-windows-msvc` -> `stable`; other hosts' toolchains keep their full name.
fn short(name: &str) -> String {
    name.strip_suffix(&format!("-{HOST}")).unwrap_or(name).to_string()
}

/// rustup's default toolchain, read from its `settings.toml` (no process). `None` when it was
/// uninstalled: rustup keeps naming it there.
pub fn default(paths: &EnvPaths) -> Option<String> {
    let text = fs::read_to_string(dir(paths).join("rustup").join("settings.toml")).ok()?;
    let line = text.lines().find_map(|l| l.trim().strip_prefix("default_toolchain"))?;
    let name = line.trim().strip_prefix('=')?.trim().trim_matches('"');
    let there = !name.is_empty() && dir(paths).join("rustup").join("toolchains").join(name).is_dir();
    there.then(|| short(name))
}

/// Installed toolchains; rustup's default comes last, which makes it glint's active version.
pub fn installed(paths: &EnvPaths) -> Vec<String> {
    let dir = dir(paths);
    if !engines::resolve(&dir, engines::get(Kind::Rust).exe).is_file() {
        return Vec::new();
    }
    let entries = fs::read_dir(dir.join("rustup").join("toolchains")).into_iter().flatten().flatten();
    let mut list: Vec<String> = entries.filter(|e| e.path().is_dir()).filter_map(|e| e.file_name().to_str().map(short)).collect();
    list.sort_by(|a, b| catalog::version_cmp(a, b));
    if let Some(i) = default(paths).and_then(|d| list.iter().position(|v| *v == d)) {
        let active = list.remove(i);
        list.push(active);
    }
    list
}

pub fn set_default(paths: &EnvPaths, name: &str) -> Result<(), String> {
    quick(paths, "rustup", &["default", name]).map(|_| ())
}

/// Runs a long rustup command; its output goes to `logs/rust.log`, its last line is the progress.
fn rustup(paths: &EnvPaths, args: &[&str], tx: &mpsc::Sender<JobMsg>, cancel: &Cancel) -> Result<(), String> {
    fs::create_dir_all(paths.logs()).map_err(|e| format!("Could not create {}: {e}", paths.logs().display()))?;
    let log = paths.logs().join("rust.log");
    let out = fs::File::create(&log).map_err(|e| format!("Could not write {}: {e}", log.display()))?;
    let err = out.try_clone().map_err(|e| format!("{e}"))?;
    let mut cmd = command(paths, "rustup");
    cmd.args(args).stdout(Stdio::from(out)).stderr(Stdio::from(err));
    let last = || {
        let text = fs::read_to_string(&log).unwrap_or_default();
        text.lines().rev().map(|l| l.rsplit('\r').next().unwrap_or(l).trim().to_string()).find(|l| !l.is_empty()).unwrap_or_default()
    };
    let status = fetch::run_cancellable(cmd, cancel, || {
        let _ = tx.send(JobMsg::Progress(last()));
    })?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("rustup {} failed ({status}): {} (full output: {})", args.join(" "), last(), log.display()))
    }
}

/// Downloads `rustup-init` for this host, checks it against the `.sha256` next to it, and
/// places it as `cargo/bin/rustup` with its proxies.
fn bootstrap(paths: &EnvPaths, tx: &mpsc::Sender<JobMsg>, cancel: &Cancel) -> Result<(), String> {
    let name = platform::exe("rustup-init");
    let url = format!("https://static.rust-lang.org/rustup/dist/{HOST}/{name}");
    let _ = tx.send(JobMsg::Progress(String::from("reading the rustup-init checksum")));
    let sums = catalog::curl_text(&format!("{url}.sha256")).ok_or_else(|| format!("Could not read {url}.sha256"))?;
    let expected = sums.split_whitespace().next().filter(|s| s.len() == 64).ok_or_else(|| format!("{url}.sha256 holds no SHA256"))?.to_string();
    let file = paths.downloads().join(&name);
    // The hash names the `.part`, so a kept one is only resumed with the same build.
    fetch::download(std::slice::from_ref(&url), &name, &expected[..12], &file, fetch::remote_size(&url), paths, tx, cancel)?;
    let _ = tx.send(JobMsg::Progress(String::from("verifying")));
    let actual = platform::sha256(&file)?;
    if !actual.eq_ignore_ascii_case(&expected) {
        let _ = fs::remove_file(&file);
        return Err(format!("SHA256 mismatch for {name}: expected {expected}, got {actual}"));
    }
    let dir = dir(paths);
    let bin = dir.join("cargo").join("bin");
    for d in [&bin, &dir.join("rustup")] {
        fs::create_dir_all(d).map_err(|e| format!("Could not create {}: {e}", d.display()))?;
    }
    let rustup = bin.join(platform::exe("rustup"));
    fs::rename(&file, &rustup).or_else(|_| fs::copy(&file, &rustup).map(|_| ())).map_err(|e| format!("Could not place {}: {e}", rustup.display()))?;
    let _ = fs::remove_file(&file);
    platform::make_executable(&rustup);
    for proxy in PROXIES {
        let link = bin.join(platform::exe(proxy));
        let _ = fs::remove_file(&link);
        fs::hard_link(&rustup, &link).or_else(|_| fs::copy(&rustup, &link).map(|_| ())).map_err(|e| format!("Could not create {}: {e}", link.display()))?;
    }
    // `rustup update` must not replace this rustup on its own (nor touch the registry doing it).
    quick(paths, "rustup", &["set", "auto-self-update", "disable"])?;
    quick(paths, "rustup", &["set", "profile", "minimal"]).map(|_| ())
}

/// One toolchain: rustup first when missing; the first toolchain becomes the default.
pub fn install(rel: &Release, paths: &EnvPaths, tx: &mpsc::Sender<JobMsg>, cancel: &Cancel) -> Result<PathBuf, String> {
    if !valid(&rel.version) {
        return Err(format!("\"{}\" is not a Rust toolchain name", rel.version));
    }
    // A minimal toolchain with rustfmt and clippy takes about 850 MB on Windows (measured).
    fetch::check_space(paths, Some(300 * 1024 * 1024))?;
    let dir = dir(paths);
    if !engines::resolve(&dir, engines::get(Kind::Rust).exe).is_file() {
        bootstrap(paths, tx, cancel)?;
    }
    let _ = tx.send(JobMsg::Progress(format!("installing toolchain {}", rel.version)));
    rustup(paths, &["toolchain", "install", &rel.version, "--profile", "minimal", "-c", "rustfmt", "-c", "clippy"], tx, cancel)?;
    if default(paths).is_none() {
        set_default(paths, &rel.version)?;
    }
    Ok(dir)
}

/// Removes a toolchain; another one becomes the default, and the last one takes rustup with it.
pub fn uninstall(paths: &EnvPaths, name: &str) -> Result<(), String> {
    quick(paths, "rustup", &["toolchain", "uninstall", name])?;
    let left = installed(paths);
    match left.last() {
        None => {
            let dir = dir(paths);
            fs::remove_dir_all(&dir).map_err(|e| format!("Could not remove {}: {e}", dir.display()))
        }
        Some(next) if default(paths).is_none() => set_default(paths, next),
        Some(_) => Ok(()),
    }
}

/// `rustc -V`, `cargo -V` of one toolchain and rustup's list, for the detail view.
pub fn summary(paths: &EnvPaths, name: &str) -> String {
    let plus = format!("+{name}");
    let line = |tool: &str, args: &[&str]| quick(paths, tool, args).unwrap_or_else(|e| e);
    format!(
        "{}\n{}\n\nToolchains (rustup toolchain list):\n{}\n\nRUSTUP_HOME={}\nCARGO_HOME={}",
        line("rustc", &[&plus, "-V"]),
        line("cargo", &[&plus, "-V"]),
        line("rustup", &["toolchain", "list"]),
        dir(paths).join("rustup").display(),
        dir(paths).join("cargo").display()
    )
}

/// `manifests.txt`: one `static.rust-lang.org/dist/<date>/channel-rust-<name>.toml` per line,
/// oldest first. The channels (tagged with their last date) and every `x.y.z` release.
pub fn index(text: &str) -> Vec<Release> {
    let mut releases: Vec<Release> = Vec::new();
    let mut channels: Vec<(&str, &str)> = Vec::new();
    for line in text.lines().map(str::trim) {
        let mut parts = line.rsplit('/');
        let (Some(file), Some(date)) = (parts.next(), parts.next()) else { continue };
        let Some(name) = file.strip_prefix("channel-rust-").and_then(|f| f.strip_suffix(".toml")) else { continue };
        if ["stable", "beta", "nightly"].contains(&name) {
            channels.retain(|(n, _)| *n != name);
            channels.push((name, date));
        } else if catalog::valid_version(name) && name.split('.').count() == 3 {
            releases.retain(|r| r.version != name);
            let mut rel = Release::new(Kind::Rust, name, &format!("https://{line}"));
            rel.tags.push(date.to_string());
            releases.push(rel);
        }
    }
    for (name, date) in channels {
        let mut rel = Release::new(Kind::Rust, name, &format!("https://static.rust-lang.org/dist/channel-rust-{name}.toml"));
        if name != "stable" {
            rel.tags.push(String::from("prerelease"));
        }
        rel.tags.push(date.to_string());
        if name == "stable" && engines::get(Kind::Rust).source().is_some_and(|s| s.pins.iter().any(|p| p.version == GNU)) {
            let mut gnu = Release::new(Kind::Rust, GNU, &rel.url);
            gnu.tags.push(String::from("GNU: no Visual Studio needed"));
            releases.push(gnu);
        }
        releases.push(rel);
    }
    releases
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn names_and_index() {
        assert!(valid("stable") && valid("nightly") && valid("1.100.1") && valid(GNU));
        assert!(!valid("-y") && !valid("stable --force") && !valid("../x") && !valid("1.100.1-x86_64-pc-windows-msvc"));
        assert_eq!(short(&format!("nightly-{HOST}")), "nightly");
        assert_eq!(short(GNU), GNU, "never the host, so it keeps its full name");
        let text = "static.rust-lang.org/dist/2026-11-12/channel-rust-1.100.0-beta.toml\nstatic.rust-lang.org/dist/2026-11-12/channel-rust-1.100.0.toml\n\
            static.rust-lang.org/dist/2026-11-27/channel-rust-1.100.1.toml\nstatic.rust-lang.org/dist/2026-11-27/channel-rust-stable.toml\n\
            static.rust-lang.org/dist/2026-11-28/channel-rust-1.101-beta.toml\nstatic.rust-lang.org/dist/2026-11-28/channel-rust-beta.toml\n\
            static.rust-lang.org/dist/2026-12-02/channel-rust-nightly.toml\n";
        let list = index(text);
        let names: Vec<&str> = list.iter().map(|r| r.version.as_str()).collect();
        let gnu = cfg!(all(windows, target_arch = "x86_64"));
        assert_eq!(names, if gnu { vec!["1.100.0", "1.100.1", GNU, "stable", "beta", "nightly"] } else { vec!["1.100.0", "1.100.1", "stable", "beta", "nightly"] });
        let stable = list.iter().find(|r| r.version == "stable").unwrap();
        assert_eq!((stable.url.as_str(), stable.tags.clone()), ("https://static.rust-lang.org/dist/channel-rust-stable.toml", vec![String::from("2026-11-27")]));
        assert_eq!(list[1].url, "https://static.rust-lang.org/dist/2026-11-27/channel-rust-1.100.1.toml");
        let merged = catalog::merged(catalog::pinned(Kind::Rust), list);
        assert_eq!(merged.iter().find(|r| r.tags.contains(&String::from("latest"))).map(|r| r.version.as_str()), Some("stable"));
    }

    #[test]
    fn default_and_installed_order() {
        let root = std::env::temp_dir().join(format!("glint-rust-unit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let paths = EnvPaths::new(root.to_str().unwrap());
        let dir = dir(&paths);
        assert!(installed(&paths).is_empty());
        for t in ["stable", "nightly", "1.99.0"] {
            fs::create_dir_all(dir.join("rustup").join("toolchains").join(format!("{t}-{HOST}"))).unwrap();
        }
        fs::create_dir_all(dir.join("cargo").join("bin")).unwrap();
        fs::write(engines::resolve(&dir, engines::get(Kind::Rust).exe), "").unwrap();
        fs::write(dir.join("rustup").join("settings.toml"), format!("version = \"12\"\ndefault_toolchain = \"nightly-{HOST}\"\nprofile = \"minimal\"\n")).unwrap();
        assert_eq!(default(&paths).as_deref(), Some("nightly"));
        assert_eq!(installed(&paths), ["1.99.0", "stable", "nightly"]);
        fs::remove_dir(dir.join("rustup").join("toolchains").join(format!("nightly-{HOST}"))).unwrap();
        assert_eq!(default(&paths), None, "a removed default is no default");
        let env = super::super::shims::env_of(Kind::Rust, &dir);
        assert_eq!(env, [("RUSTUP_HOME", dir.join("rustup")), ("CARGO_HOME", dir.join("cargo"))]);
        let _ = fs::remove_dir_all(root);
    }

    /// Every file and dir under the user's own `~/.rustup` and `~/.cargo`: (path, size, mtime).
    fn user_rust() -> Vec<(PathBuf, u64, Option<std::time::SystemTime>)> {
        fn walk(dir: &Path, out: &mut Vec<(PathBuf, u64, Option<std::time::SystemTime>)>) {
            for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
                let Ok(meta) = fs::symlink_metadata(entry.path()) else { continue };
                out.push((entry.path(), meta.len(), meta.modified().ok()));
                if meta.is_dir() {
                    walk(&entry.path(), out);
                }
            }
        }
        let home = PathBuf::from(std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).unwrap());
        let mut out = Vec::new();
        for d in [home.join(".rustup"), home.join(".cargo")] {
            if let Ok(meta) = fs::metadata(&d) {
                out.push((d.clone(), meta.len(), meta.modified().ok()));
            }
            walk(&d, &mut out);
        }
        // The user's own cargo (other builds on this machine, e.g. of glint itself) keeps writing
        // its download cache and last-use database; `~/.rustup` and `~/.cargo/bin` stay compared.
        let cargo = home.join(".cargo");
        let shared = [".global-cache", ".package-cache", ".package-cache-mutate", "registry", "git"];
        out.retain(|(p, _, _)| *p != cargo && !shared.iter().any(|s| p.starts_with(cargo.join(s))));
        out.sort();
        out
    }

    fn size(dir: &Path) -> u64 {
        fs::read_dir(dir).into_iter().flatten().flatten().map(|e| match fs::symlink_metadata(e.path()) {
            Ok(m) if m.is_dir() => size(&e.path()),
            Ok(m) => m.len(),
            Err(_) => 0,
        }).sum()
    }

    /// The whole flow on a scratch root (`%TEMP%\glint-rust\real`, APPDATA/LOCALAPPDATA there):
    /// rustup + a toolchain, `cargo new`/`cargo run` through the shim, a second toolchain (GNU on
    /// Windows x64) made active, both uninstalled; the user's own Rust must not change.
    #[test]
    #[ignore]
    fn real_rust() {
        use super::super::{scratch, EnvState};
        let before = user_rust();
        let registry = || {
            cfg!(windows)
                && Command::new("reg").args(["query", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Rustup"]).output().is_ok_and(|o| o.status.success())
        };
        let reg_before = registry();
        let root = std::env::temp_dir().join("glint-rust").join("real");
        let _ = fs::remove_dir_all(&root);
        for var in ["APPDATA", "LOCALAPPDATA", "XDG_CONFIG_HOME", "XDG_DATA_HOME"] {
            std::env::set_var(var, root.join("config"));
        }
        fs::create_dir_all(root.join("config")).unwrap();
        let mut settings = super::super::super::config::Settings::default();
        settings.env_root = root.join("data").display().to_string();
        settings.env_autostart = false;
        let mut env = EnvState::load(&settings);
        let pinned = |v: &str| catalog::pinned(Kind::Rust).into_iter().find(|r| r.version == v).unwrap();
        let started = std::time::Instant::now();
        env.start_install(pinned("stable")).unwrap();
        scratch::wait(&mut env, "rust stable", 1800, |e| e.job.is_none());
        assert!(env.last_error.is_none(), "{:?}", env.last_error);
        println!("stable installed in {:?}; installed {:?}; active {:?}", started.elapsed(), env.versions(Kind::Rust), env.active(Kind::Rust));
        assert_eq!(env.active(Kind::Rust).as_deref(), Some("stable"));
        let shim = env.shim_dir().join(if cfg!(windows) { "cargo.cmd" } else { "cargo" });
        assert!(shim.is_file(), "{}", shim.display());
        println!("shim {}:\n{}", shim.display(), fs::read_to_string(&shim).unwrap());
        let cargo = |dir: &Path, args: &[&str]| {
            let mut cmd = Command::new(&shim);
            // What the outer `cargo test` passes down must not steer glint's cargo.
            for var in ["RUSTUP_TOOLCHAIN", "RUSTUP_HOME", "CARGO_HOME", "RUSTC", "RUSTDOC", "RUSTC_WRAPPER", "RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "CARGO_TARGET_DIR", "CARGO_BUILD_TARGET_DIR", "CARGO"] {
                cmd.env_remove(var);
            }
            let out = run_hidden(&mut cmd).args(args).current_dir(dir).stdin(Stdio::null()).output().unwrap();
            (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
        };
        let work = root.join("work");
        fs::create_dir_all(&work).unwrap();
        let (ok, out) = cargo(&work, &["new", "hello", "--vcs", "none"]);
        assert!(ok, "{out}");
        let hello = work.join("hello");
        #[cfg(windows)]
        let link = super::super::doctor::msvc_install();
        #[cfg(not(windows))]
        let link: Option<PathBuf> = None;
        println!("MSVC link.exe: {link:?}");
        if !cfg!(windows) || link.is_some() {
            let (ok, out) = cargo(&hello, &["run"]);
            println!("cargo run (stable, host toolchain): ok={ok}\n{out}");
            assert!(ok && out.contains("Hello, world!"), "{out}");
        }
        let second = if cfg!(all(windows, target_arch = "x86_64")) { GNU } else { "beta" };
        env.start_install(pinned(second)).unwrap();
        scratch::wait(&mut env, second, 1800, |e| e.job.is_none());
        assert!(env.last_error.is_none(), "{:?}", env.last_error);
        assert_eq!(env.active(Kind::Rust).as_deref(), Some("stable"), "a later install keeps the default");
        env.set_active(Kind::Rust, second.to_string(), &mut settings).unwrap();
        assert_eq!(env.active(Kind::Rust).as_deref(), Some(second));
        let shown = quick(&env.paths, "rustup", &["show", "active-toolchain"]).unwrap();
        println!("after switch: rustup show active-toolchain = {shown}");
        assert!(shown.starts_with(second), "{shown}");
        let (ok, out) = cargo(&hello, &["run"]);
        println!("cargo run ({second}): ok={ok}\n{out}");
        if !cfg!(windows) || link.is_some() || second != GNU {
            assert!(ok && out.contains("Hello, world!"), "{out}");
        }
        env.set_active(Kind::Rust, String::from("stable"), &mut settings).unwrap();
        assert_eq!(default(&env.paths).as_deref(), Some("stable"));
        println!("summary:\n{}", summary(&env.paths, "stable"));
        let dir = dir(&env.paths);
        let toolchains: Vec<String> = fs::read_dir(dir.join("rustup").join("toolchains")).unwrap().flatten().map(|e| format!("{} {}", e.file_name().to_string_lossy(), fetch::human_size(size(&e.path())))).collect();
        println!("apps/rust size with two toolchains: {} ({}); hello target: {}", fetch::human_size(size(&dir)), toolchains.join(", "), fetch::human_size(size(&hello.join("target"))));
        fetch::uninstall(&env.paths, Kind::Rust, "stable").unwrap();
        env.refresh();
        assert_eq!(env.versions(Kind::Rust), [second], "the other one became the default");
        assert_eq!(default(&env.paths).as_deref(), Some(second));
        fetch::uninstall(&env.paths, Kind::Rust, second).unwrap();
        env.refresh();
        assert!(env.versions(Kind::Rust).is_empty() && !dir.exists() && !shim.exists());
        drop(env);
        let after = user_rust();
        let changed: Vec<_> = after.iter().filter(|e| before.binary_search(e).is_err()).chain(before.iter().filter(|e| after.binary_search(e).is_err())).collect();
        assert!(changed.is_empty(), "the user's ~/.rustup or ~/.cargo changed: {changed:#?}");
        assert_eq!(registry(), reg_before, "HKCU Uninstall\\Rustup changed");
        println!("user ~/.rustup and ~/.cargo unchanged ({} entries compared); Uninstall\\Rustup key present before/after: {reg_before}", before.len());
        let _ = fs::remove_dir_all(&root);
    }
}
