//! "Start glint when I log in": the OS login entry itself is the setting, so the Settings
//! checkbox shows what the OS has, not a config key. The entry runs `glint --ui --tray`.

use std::path::Path;
#[cfg(not(windows))]
use std::{fs, path::PathBuf};

#[cfg(windows)]
use std::process::Command;

#[cfg(windows)]
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
pub(super) const LAUNCH_AGENT_ID: &str = "io.github.madmouse17.glint";

/// Where the entry lives: a registry key on Windows, a file elsewhere. Tests point it at scratch.
pub struct Login {
    #[cfg(windows)]
    key: String,
    #[cfg(not(windows))]
    file: PathBuf,
}

impl Login {
    pub fn system() -> Self {
        #[cfg(windows)]
        {
            Self { key: RUN_KEY.to_string() }
        }
        #[cfg(not(windows))]
        {
            let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
            Self::in_home(&home)
        }
    }

    #[cfg(windows)]
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn in_key(key: &str) -> Self {
        Self { key: key.to_string() }
    }

    /// `~/Library/LaunchAgents/<id>.plist` on macOS, `$XDG_CONFIG_HOME/autostart/glint.desktop` elsewhere.
    #[cfg(not(windows))]
    pub fn in_home(home: &Path) -> Self {
        #[cfg(target_os = "macos")]
        let file = home.join("Library").join("LaunchAgents").join(format!("{LAUNCH_AGENT_ID}.plist"));
        #[cfg(not(target_os = "macos"))]
        let file = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"))
            .join("autostart")
            .join("glint.desktop");
        Self { file }
    }

    /// The OS has an entry for glint (whatever exe it points at).
    pub fn enabled(&self) -> bool {
        self.read().is_some()
    }

    pub fn set(&self, on: bool, exe: &Path) -> Result<(), String> {
        if on {
            self.write(&entry(exe))
        } else {
            self.remove()
        }
    }

    /// At launch: an entry that points at another exe (glint was moved) is re-pointed at this one.
    pub fn refresh(&self, exe: &Path) -> bool {
        match self.read() {
            Some(text) => {
                if text != entry(exe) {
                    let _ = self.write(&entry(exe));
                }
                true
            }
            None => false,
        }
    }

    #[cfg(windows)]
    fn read(&self) -> Option<String> {
        let out = reg(&["query", &self.key, "/v", "glint"]).ok()?;
        out.lines().find_map(|line| {
            let (name, rest) = line.trim().split_once("REG_SZ")?;
            (name.trim() == "glint").then(|| rest.trim().to_string())
        })
    }

    #[cfg(windows)]
    fn write(&self, value: &str) -> Result<(), String> {
        reg(&["add", &self.key, "/v", "glint", "/t", "REG_SZ", "/d", value, "/f"]).map(drop)
    }

    #[cfg(windows)]
    fn remove(&self) -> Result<(), String> {
        if self.read().is_none() {
            return Ok(());
        }
        reg(&["delete", &self.key, "/v", "glint", "/f"]).map(drop)
    }

    #[cfg(not(windows))]
    fn read(&self) -> Option<String> {
        fs::read_to_string(&self.file).ok()
    }

    #[cfg(not(windows))]
    fn write(&self, text: &str) -> Result<(), String> {
        if let Some(dir) = self.file.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
        }
        fs::write(&self.file, text).map_err(|e| format!("Could not write {}: {e}", self.file.display()))
    }

    #[cfg(not(windows))]
    fn remove(&self) -> Result<(), String> {
        match fs::remove_file(&self.file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("Could not remove {}: {e}", self.file.display())),
            _ => Ok(()),
        }
    }
}

#[cfg(windows)]
fn reg(args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new("reg.exe");
    cmd.args(args);
    super::env::platform::run_hidden(&mut cmd);
    let out = cmd.output().map_err(|e| format!("Could not run reg.exe: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(format!("reg.exe {}: {}", args[0], String::from_utf8_lossy(&out.stderr).trim()))
    }
}

/// The entry text for this OS.
fn entry(exe: &Path) -> String {
    #[cfg(windows)]
    return run_value(exe);
    #[cfg(target_os = "macos")]
    return plist(exe);
    #[cfg(not(any(windows, target_os = "macos")))]
    return desktop(exe);
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn run_value(exe: &Path) -> String {
    format!("\"{}\" --ui --tray", exe.display())
}

#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn plist(exe: &Path) -> String {
    let xml = exe.display().to_string().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n\
         \t<key>Label</key>\n\t<string>{LAUNCH_AGENT_ID}</string>\n\
         \t<key>ProgramArguments</key>\n\t<array>\n\t\t<string>{xml}</string>\n\t\t<string>--ui</string>\n\t\t<string>--tray</string>\n\t</array>\n\
         \t<key>RunAtLoad</key>\n\t<true/>\n\
         </dict>\n</plist>\n"
    )
}

/// XDG autostart entry.
#[cfg_attr(not(any(all(unix, not(target_os = "macos")), test)), allow(dead_code))]
fn desktop(exe: &Path) -> String {
    let exec = desktop_exec(exe);
    format!(
        "[Desktop Entry]\nType=Application\nName=glint\nComment=Local dev stack\nExec={exec} --ui --tray\nTerminal=false\nX-GNOME-Autostart-enabled=true\n"
    )
}

/// `exe` as the quoted program of a Desktop Entry `Exec=`: `"`, `` ` ``, `$` and `\` are
/// backslash-escaped inside the quotes, then every `\` is doubled for the string value; `%` is `%%`.
pub(super) fn desktop_exec(exe: &Path) -> String {
    let mut quoted = String::new();
    for c in exe.display().to_string().chars() {
        match c {
            '"' | '`' | '$' | '\\' => {
                quoted.push('\\');
                quoted.push(c);
            }
            '%' => quoted.push_str("%%"),
            _ => quoted.push(c),
        }
    }
    format!("\"{}\"", quoted.replace('\\', "\\\\"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_texts() {
        assert_eq!(run_value(Path::new(r"C:\Program Files\glint\glint.exe")), r#""C:\Program Files\glint\glint.exe" --ui --tray"#);
        let p = plist(Path::new("/Applications/a&b/glint"));
        assert!(p.contains("<string>/Applications/a&amp;b/glint</string>\n\t\t<string>--ui</string>\n\t\t<string>--tray</string>"));
        assert!(p.contains("<string>io.github.madmouse17.glint</string>") && p.contains("<key>RunAtLoad</key>\n\t<true/>"));
        let d = desktop(Path::new("/opt/my glint/100%/gl\"int"));
        assert!(d.starts_with("[Desktop Entry]\nType=Application\n"));
        assert!(d.contains("Exec=\"/opt/my glint/100%%/gl\\\\\"int\" --ui --tray\n"), "{d}");
    }

    #[cfg(windows)]
    #[test]
    fn run_key_read_write_remove() {
        const KEY: &str = r"HKCU\Software\glint-test\Run";
        let login = Login::in_key(KEY);
        let exe = Path::new(r"C:\scratch dir\glint.exe");
        assert!(!login.enabled());
        login.set(true, exe).unwrap();
        assert_eq!(login.read().as_deref(), Some(r#""C:\scratch dir\glint.exe" --ui --tray"#));
        // Moved exe: refresh re-points the entry.
        let moved = Path::new(r"C:\moved\glint.exe");
        assert!(login.refresh(moved));
        assert_eq!(login.read(), Some(run_value(moved)));
        login.set(false, exe).unwrap();
        assert!(!login.enabled() && !login.refresh(exe));
        login.set(false, exe).unwrap();
        let _ = reg(&["delete", r"HKCU\Software\glint-test", "/f"]);
    }

    #[cfg(not(windows))]
    #[test]
    fn file_entry_write_remove() {
        let home = std::env::temp_dir().join(format!("glint-tray-login-{}", std::process::id()));
        let login = Login { file: home.join("entry") };
        assert!(!login.enabled());
        login.set(true, Path::new("/a/glint")).unwrap();
        assert_eq!(login.read(), Some(entry(Path::new("/a/glint"))));
        assert!(login.refresh(Path::new("/b/glint")));
        assert_eq!(login.read(), Some(entry(Path::new("/b/glint"))));
        login.set(false, Path::new("/b/glint")).unwrap();
        assert!(!login.enabled());
        let _ = fs::remove_dir_all(home);
    }
}
