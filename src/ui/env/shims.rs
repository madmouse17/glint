//! Global CLI shims in `<root>\bin` and the user PATH entry that exposes them.

use std::fs;
use std::path::{Path, PathBuf};

use super::engines::{self, ENGINES};
use super::paths::Kind;

/// One command in the shim dir.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub name: &'static str,
    /// The interpreter (when the shim runs through another kind) and the program.
    pub argv: Vec<PathBuf>,
    /// Fixed arguments before the caller's own.
    pub args: Vec<&'static str>,
    /// Variables set for this one invocation (`JAVA_HOME`).
    pub env: Vec<(&'static str, PathBuf)>,
    pub owner: Kind,
}

/// The environment variables an engine declares, resolved against its active install dir.
pub fn env_of(kind: Kind, dir: &Path) -> Vec<(&'static str, PathBuf)> {
    engines::get(kind)
        .env
        .iter()
        .map(|(name, rel)| {
            // `{root}/x` is shared by every version: install dirs are always `<root>/apps/<dir>`.
            let path = match rel.strip_prefix("{root}/") {
                Some(shared) => dir.ancestors().nth(2).unwrap_or(dir).join(shared.replace('/', std::path::MAIN_SEPARATOR_STR)),
                None if rel.is_empty() => dir.to_path_buf(),
                None => dir.join(rel),
            };
            (*name, path)
        })
        .collect()
}

/// Every table shim whose engine has an active install dir. A shim that runs `via` another
/// kind (Composer through PHP) needs that kind too. When two engines declare the same name
/// (`dart`: the Dart SDK and Flutter), the first in table order owns it.
pub fn targets(active: impl Fn(Kind) -> Option<PathBuf>, windows: bool) -> Vec<Target> {
    let mut out: Vec<Target> = Vec::new();
    for engine in ENGINES {
        let Some(dir) = active(engine.kind) else { continue };
        for shim in engine.shims {
            if out.iter().any(|t| t.name == shim.name) {
                continue;
            }
            let mut argv = Vec::new();
            if let Some(via) = shim.via {
                let Some(runner) = active(via) else { continue };
                argv.push(engines::resolve_for(&runner, engines::get(via).exe, windows));
            }
            argv.push(engines::resolve_for(&dir, shim.path, windows));
            out.push(Target { name: shim.name, argv, args: shim.args.to_vec(), env: env_of(engine.kind, &dir), owner: engine.kind });
        }
    }
    out
}

/// Shim file names and contents: `.cmd` files on Windows, `sh` scripts elsewhere.
pub fn shim_files(targets: &[Target], windows: bool) -> Vec<(String, String)> {
    targets
        .iter()
        .map(|t| {
            let mut words: Vec<String> = t.argv.iter().map(|p| format!("\"{}\"", p.display())).collect();
            words.extend(t.args.iter().map(|a| a.to_string()));
            let line = words.join(" ");
            if windows {
                let text = if t.env.is_empty() {
                    format!("@{line} %*\r\n")
                } else {
                    // `setlocal` keeps the variables out of the calling console.
                    let sets: String = t.env.iter().map(|(k, v)| format!("set \"{k}={}\"\r\n", v.display())).collect();
                    format!("@echo off\r\nsetlocal\r\n{sets}{line} %*\r\n")
                };
                (format!("{}.cmd", t.name), text)
            } else {
                let sets: String = t.env.iter().map(|(k, v)| format!("export {k}=\"{}\"\n", v.display())).collect();
                (t.name.to_string(), format!("#!/bin/sh\n{sets}exec {line} \"$@\"\n"))
            }
        })
        .collect()
}

/// Rewrites `dir`, removing shims whose kind is no longer installed.
pub fn write(dir: &Path, targets: &[Target]) -> Result<(), String> {
    let windows = cfg!(windows);
    let files = shim_files(targets, windows);
    fs::create_dir_all(dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    for name in ENGINES.iter().flat_map(|e| e.shims.iter().map(|s| s.name)) {
        let file = if windows { format!("{name}.cmd") } else { name.to_string() };
        if !files.iter().any(|(f, _)| f == &file) {
            let _ = fs::remove_file(dir.join(&file));
        }
    }
    for (file, text) in files {
        let path = dir.join(&file);
        fs::write(&path, text).map_err(|e| format!("Could not write {}: {e}", path.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o755));
        }
    }
    Ok(())
}

const SEP: char = if cfg!(windows) { ';' } else { ':' };

fn same_dir(entry: &str, dir: &str) -> bool {
    let norm = |s: &str| {
        let s = s.trim().trim_end_matches(['\\', '/']).to_string();
        if cfg!(windows) {
            s.to_lowercase()
        } else {
            s
        }
    };
    !entry.trim().is_empty() && norm(entry) == norm(dir)
}

pub fn path_has(existing: &str, dir: &str) -> bool {
    existing.split(SEP).any(|e| same_dir(e, dir))
}

/// `dir` first, every other entry untouched; unchanged when already present.
pub fn path_with(existing: &str, dir: &str) -> String {
    if path_has(existing, dir) {
        existing.to_string()
    } else if existing.is_empty() {
        dir.to_string()
    } else {
        format!("{dir}{SEP}{existing}")
    }
}

/// Every entry except `dir`, in order, byte for byte.
pub fn path_without(existing: &str, dir: &str) -> String {
    if !path_has(existing, dir) {
        return existing.to_string();
    }
    existing
        .split(SEP)
        .filter(|e| !same_dir(e, dir))
        .collect::<Vec<_>>()
        .join(&SEP.to_string())
}

/// Explicit user action only: writes each variable to the user environment
/// (`HKCU\Environment` on Windows). Never called without a click on its own button.
pub fn set_user_env(vars: &[(&'static str, PathBuf)]) -> Result<(), String> {
    for (name, value) in vars {
        user_path::set_var(name, &value.to_string_lossy())?;
    }
    Ok(())
}

/// Is `dir` on the persistent user PATH?
pub fn on_user_path(dir: &Path) -> Result<bool, String> {
    Ok(path_has(&user_path::read()?, &dir.to_string_lossy()))
}

/// Explicit user action only: add or remove `dir` on the user PATH (never the machine PATH).
pub fn set_on_user_path(dir: &Path, on: bool) -> Result<bool, String> {
    let dir = dir.to_string_lossy();
    let old = user_path::read()?;
    let new = if on { path_with(&old, &dir) } else { path_without(&old, &dir) };
    if new != old {
        user_path::write(&new)?;
    }
    Ok(on)
}

#[cfg(windows)]
mod user_path {
    use std::process::{Command, Stdio};

    use super::super::platform::run_hidden;

    // Registry API, not [Environment]::Get/SetEnvironmentVariable: those expand %VAR% entries
    // and rewrite REG_EXPAND_SZ as REG_SZ. The temporary variable only triggers the
    // WM_SETTINGCHANGE broadcast so new terminals see the change.
    const READ: &str = "[Console]::OutputEncoding = [Text.Encoding]::UTF8; \
        $k = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment'); \
        [Console]::Out.Write($k.GetValue('Path', '', 'DoNotExpandEnvironmentNames'))";
    const WRITE: &str = "$k = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true); \
        $kind = if ($k.GetValueNames() -contains 'Path') { $k.GetValueKind('Path') } else { 'ExpandString' }; \
        $k.SetValue('Path', $env:GLINT_NEW_PATH, $kind); \
        [Environment]::SetEnvironmentVariable('GLINT_PATH_REFRESH', '1', 'User'); \
        [Environment]::SetEnvironmentVariable('GLINT_PATH_REFRESH', $null, 'User')";

    fn powershell(script: &str, new_path: Option<&str>) -> Result<String, String> {
        let mut cmd = Command::new("powershell");
        run_hidden(&mut cmd).args(["-NoProfile", "-NonInteractive", "-Command", script]);
        if let Some(value) = new_path {
            cmd.env("GLINT_NEW_PATH", value);
        }
        let out = cmd
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("Could not run powershell: {e}"))?;
        if !out.status.success() {
            return Err(format!("Could not update the user PATH: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    pub fn read() -> Result<String, String> {
        powershell(READ, None)
    }

    /// `[Environment]::SetEnvironmentVariable(name, value, 'User')`; name and value travel
    /// in the environment, never in the script text.
    pub fn set_var(name: &str, value: &str) -> Result<(), String> {
        let mut cmd = Command::new("powershell");
        run_hidden(&mut cmd).args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "[Environment]::SetEnvironmentVariable($env:GLINT_VAR_NAME, $env:GLINT_VAR_VALUE, 'User')",
        ]);
        let out = cmd
            .env("GLINT_VAR_NAME", name)
            .env("GLINT_VAR_VALUE", value)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("Could not run powershell: {e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            Err(format!("Could not set {name}: {}", String::from_utf8_lossy(&out.stderr).trim()))
        }
    }

    pub fn write(value: &str) -> Result<(), String> {
        powershell(WRITE, Some(value)).map(|_| ())
    }
}

#[cfg(not(windows))]
mod user_path {
    //! One marked line in `~/.profile` (and `~/.zprofile` when it exists).
    use std::fs;
    use std::path::PathBuf;

    const MARK: &str = "# glint";

    fn files() -> Vec<PathBuf> {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
        let zprofile = home.join(".zprofile");
        let mut out = vec![home.join(".profile")];
        if zprofile.is_file() {
            out.push(zprofile);
        }
        out
    }

    /// The PATH the shell profile adds, rebuilt from the marked line.
    pub fn read() -> Result<String, String> {
        let text = fs::read_to_string(&files()[0]).unwrap_or_default();
        let dir = text
            .lines()
            .find(|l| l.ends_with(MARK))
            .and_then(|l| l.strip_prefix("export PATH=\""))
            .and_then(|l| l.split(":$PATH").next())
            .unwrap_or("");
        Ok(dir.to_string())
    }

    /// One marked `export` line per variable in the same profile files.
    pub fn set_var(name: &str, value: &str) -> Result<(), String> {
        let mark = format!("# glint {name}");
        for file in files() {
            let text = fs::read_to_string(&file).unwrap_or_default();
            let mut lines: Vec<String> = text.lines().filter(|l| !l.ends_with(&mark)).map(str::to_string).collect();
            lines.push(format!("export {name}=\"{value}\" {mark}"));
            let mut out = lines.join("\n");
            out.push('\n');
            fs::write(&file, out).map_err(|e| format!("Could not write {}: {e}", file.display()))?;
        }
        Ok(())
    }

    pub fn write(value: &str) -> Result<(), String> {
        for file in files() {
            let text = fs::read_to_string(&file).unwrap_or_default();
            let mut lines: Vec<String> = text.lines().filter(|l| !l.ends_with(MARK)).map(str::to_string).collect();
            if !value.is_empty() {
                lines.push(format!("export PATH=\"{value}:$PATH\" {MARK}"));
            }
            let mut out = lines.join("\n");
            out.push('\n');
            fs::write(&file, out).map_err(|e| format!("Could not write {}: {e}", file.display()))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shims_windows() {
        let active = |kind: Kind| match kind {
            Kind::Php => Some(PathBuf::from(r"C:\Users\A B\glint\apps\php-8.4.1")),
            Kind::Mysql => Some(PathBuf::from(r"C:\g\apps\mysql-8.4.3")),
            Kind::Composer => Some(PathBuf::from(r"C:\g\apps\composer")),
            Kind::Node => Some(PathBuf::from(r"C:\g\apps\node-26.14.0")),
            Kind::Redis => Some(PathBuf::from(r"C:\g\apps\redis-8.12.0")),
            _ => None,
        };
        let files = shim_files(&targets(active, true), true);
        let get = |n: &str| files.iter().find(|(f, _)| f == n).map(|(_, c)| c.as_str());
        assert_eq!(get("php.cmd"), Some("@\"C:\\Users\\A B\\glint\\apps\\php-8.4.1\\php.exe\" %*\r\n"));
        assert_eq!(
            get("composer.cmd"),
            Some("@\"C:\\Users\\A B\\glint\\apps\\php-8.4.1\\php.exe\" \"C:\\g\\apps\\composer\\composer.phar\" %*\r\n")
        );
        assert!(get("mysqldump.cmd").unwrap().contains(r"mysql-8.4.3\bin\mysqldump.exe"));
        assert_eq!(get("httpd.cmd"), None);
        assert_eq!(get("mkcert.cmd"), None);
        assert_eq!(get("node.cmd"), Some("@\"C:\\g\\apps\\node-26.14.0\\node.exe\" %*\r\n"));
        assert_eq!(get("npm.cmd"), Some("@\"C:\\g\\apps\\node-26.14.0\\npm.cmd\" %*\r\n"));
        assert!(get("npx.cmd").is_some() && get("corepack.cmd").is_some());
        assert!(get("redis-cli.cmd").unwrap().contains(r"redis-8.12.0\redis-cli.exe"));
        assert_eq!(get("pnpm.cmd"), Some("@\"C:\\g\\apps\\node-26.14.0\\corepack.cmd\" pnpm %*\r\n"));
        let only_composer = |kind: Kind| (kind == Kind::Composer).then(|| PathBuf::from(r"C:\g\apps\composer"));
        assert!(targets(only_composer, true).is_empty(), "composer needs a PHP");
    }

    #[test]
    fn shims_set_env_and_resolve_clashes() {
        let both = |kind: Kind| match kind {
            Kind::Dart => Some(PathBuf::from(r"C:\g\apps\dart-3.14.2")),
            Kind::Flutter => Some(PathBuf::from(r"C:\g\apps\flutter-3.50.1")),
            Kind::Jdk => Some(PathBuf::from(r"C:\g\apps\jdk-21.0.13.1")),
            Kind::AndroidTools => Some(PathBuf::from(r"C:\g\apps\android-tools-15859902")),
            Kind::Bun => Some(PathBuf::from(r"C:\g\apps\bun-1.4.5")),
            _ => None,
        };
        let list = targets(both, true);
        let dart: Vec<&Target> = list.iter().filter(|t| t.name == "dart").collect();
        assert_eq!(dart.len(), 1);
        assert_eq!(dart[0].owner, Kind::Dart, "the standalone SDK owns `dart`");
        let files = shim_files(&list, true);
        let get = |n: &str| files.iter().find(|(f, _)| f == n).map(|(_, c)| c.as_str()).unwrap();
        assert_eq!(
            get("java.cmd"),
            "@echo off\r\nsetlocal\r\nset \"JAVA_HOME=C:\\g\\apps\\jdk-21.0.13.1\"\r\n\"C:\\g\\apps\\jdk-21.0.13.1\\bin\\java.exe\" %*\r\n"
        );
        assert!(get("flutter.cmd").contains("set \"FLUTTER_ROOT=C:\\g\\apps\\flutter-3.50.1\"") && get("flutter.cmd").contains(r"bin\flutter.bat"));
        // Global Bun installs live outside the version directory, so they survive a version change.
        #[cfg(windows)]
        assert!(get("bun.cmd").contains("set \"BUN_INSTALL=C:\\g\\data\\bun\"\r\n") && get("bun.cmd").contains(r"bun-1.4.5\bun.exe"));
        assert!(get("sdkmanager.cmd").contains("set \"ANDROID_HOME=") && get("sdkmanager.cmd").contains("set \"ANDROID_SDK_ROOT="));
        let only_flutter = |kind: Kind| (kind == Kind::Flutter).then(|| PathBuf::from(r"C:\g\apps\flutter-3.50.1"));
        let list = targets(only_flutter, true);
        assert_eq!(list.iter().find(|t| t.name == "dart").map(|t| t.owner), Some(Kind::Flutter));
    }

    #[test]
    fn shims_unix() {
        let active = |kind: Kind| (kind == Kind::Php).then(|| PathBuf::from("/opt/g/php"));
        let files = shim_files(&targets(active, false), false);
        assert_eq!(files[0].0, "php");
        assert!(files[0].1.starts_with("#!/bin/sh\nexec \"/opt/g/php"));
        assert!(files[0].1.ends_with("\"$@\"\n"));
    }

    #[cfg(windows)]
    #[test]
    fn path_strings() {
        let dir = r"C:\Users\a\AppData\Local\glint\bin";
        assert_eq!(path_with("", dir), dir);
        let p = path_with(r"C:\x;%USERPROFILE%\bin;;D:\y", dir);
        assert_eq!(p, format!(r"{dir};C:\x;%USERPROFILE%\bin;;D:\y"));
        assert_eq!(path_with(&p, dir), p, "idempotent");
        assert_eq!(path_with(r"c:\users\A\appdata\local\GLINT\bin\;C:\x", dir), r"c:\users\A\appdata\local\GLINT\bin\;C:\x");
        assert_eq!(path_without(&p, dir), r"C:\x;%USERPROFILE%\bin;;D:\y");
        assert_eq!(path_without(r"C:\x;c:\users\a\appdata\local\glint\bin\", dir), r"C:\x");
        assert_eq!(path_without(r"C:\x", dir), r"C:\x");
        assert_eq!(path_without("", dir), "");
    }
}
