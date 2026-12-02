use std::path::PathBuf;
use std::process::Command;

pub fn default_data_root() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Some(base) = std::env::var_os("LOCALAPPDATA") {
            return PathBuf::from(base).join("glint");
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join("Library").join("Application Support").join("glint");
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Some(base) = std::env::var_os("XDG_DATA_HOME") {
            if !base.is_empty() {
                return PathBuf::from(base).join("glint");
            }
        }
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(".local").join("share").join("glint");
        }
    }
    PathBuf::from(".glint")
}

pub fn run_hidden(cmd: &mut Command) -> &mut Command {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = cmd;
    }
    cmd
}

/// Free bytes on the volume that holds `path`; `None` when it cannot be read.
pub fn free_space(path: &std::path::Path) -> Option<u64> {
    #[cfg(target_os = "windows")]
    {
        let out = run_hidden(Command::new("powershell").args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "[System.IO.DriveInfo]::new([System.IO.Path]::GetPathRoot($env:GLINT_SPACE_PATH)).AvailableFreeSpace",
        ]))
        .env("GLINT_SPACE_PATH", path)
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
        String::from_utf8_lossy(&out.stdout).trim().parse().ok()
    }
    #[cfg(not(target_os = "windows"))]
    {
        let out = Command::new("df").arg("-Pk").arg(path).output().ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        let kb: u64 = text.lines().nth(1)?.split_whitespace().nth(3)?.parse().ok()?;
        Some(kb * 1024)
    }
}

/// Windows open-file dialog through PowerShell (no extra crates); `Ok(None)` when cancelled.
pub fn pick_file() -> Result<Option<PathBuf>, String> {
    dialog(
        "$d = New-Object System.Windows.Forms.OpenFileDialog; \
         $d.Title = 'Install engine from file'; \
         $d.Filter = 'Engine archives (*.zip;*.phar;*.exe)|*.zip;*.phar;*.exe|All files (*.*)|*.*'; \
         if ($d.ShowDialog($o) -eq 'OK') { $d.FileName }",
        "",
    )
}

/// Windows folder dialog for the site form's "Browse"; `start` preselects a folder.
pub fn pick_folder(start: &str) -> Result<Option<PathBuf>, String> {
    dialog(
        "$d = New-Object System.Windows.Forms.FolderBrowserDialog; \
         $d.Description = 'Site folder'; $d.SelectedPath = $env:GLINT_PICK_START; \
         if ($d.ShowDialog($o) -eq 'OK') { $d.SelectedPath }",
        start,
    )
}

fn dialog(body: &str, start: &str) -> Result<Option<PathBuf>, String> {
    #[cfg(target_os = "windows")]
    {
        let script = format!(
            "Add-Type -AssemblyName System.Windows.Forms; \
             [Console]::OutputEncoding = [Text.Encoding]::UTF8; \
             $o = New-Object System.Windows.Forms.Form -Property @{{TopMost = $true}}; {body}"
        );
        let out = run_hidden(Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-STA", "-Command", &script]))
            .env("GLINT_PICK_START", start)
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|e| format!("Could not open the dialog: {e}"))?;
        let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
        Ok((!path.is_empty()).then(|| PathBuf::from(path)))
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (body, start);
        Err(String::from("unsupported on this platform"))
    }
}
