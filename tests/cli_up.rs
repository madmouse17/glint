//! Real per-project versions through the built binary on a scratch root
//! (`%TEMP%\glint-up\real`, kept between runs so PHP downloads once): PHP 8.3 and 8.4 and
//! Composer installed through `glint env install`, `.php-version` and friends in nested
//! folders, the not-installed note, exit codes, stdin, Ctrl+Break and the startup overhead.
//! `src/ui/env/project.rs`'s `real_up` reuses this root for `glint env up`.
//! Run: `cargo test --test cli_up -- --ignored --nocapture`
#![cfg(feature = "gui")]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

/// The long spelling of `%TEMP%`: Apache and nginx want no 8.3 short names.
fn root() -> PathBuf {
    let temp = std::env::temp_dir();
    let long = std::fs::canonicalize(&temp).map(|p| PathBuf::from(p.to_string_lossy().trim_start_matches(r"\\?\"))).unwrap_or(temp);
    long.join("glint-up").join("real")
}

fn scoped<'a>(cmd: &'a mut Command, root: &Path) -> &'a mut Command {
    cmd.env("APPDATA", root.join("config"))
        .env("LOCALAPPDATA", root.join("local"))
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_DATA_HOME", root.join("local"));
    if !cfg!(windows) {
        cmd.env("HOME", root.join("home"));
    }
    cmd
}

fn glint(root: &Path, args: &[&str]) -> (i32, String, String) {
    let out = scoped(Command::new(env!("CARGO_BIN_EXE_glint")).arg("env").args(args), root).stdin(Stdio::null()).output().unwrap();
    let (stdout, stderr) = (String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned());
    let shown: String = stdout.chars().take(300).collect();
    println!("$ glint env {}  -> {:?}\n{shown}{stderr}", args.join(" "), out.status.code());
    (out.status.code().unwrap_or(-1), stdout, stderr)
}

/// A shim (or any program) in `dir` with the scratch variables.
fn run_in(root: &Path, program: &Path, args: &[&str], dir: &Path) -> Output {
    scoped(Command::new(program).args(args).current_dir(dir), root).stdin(Stdio::null()).output().unwrap()
}

fn text(out: &Output) -> (String, String) {
    (String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

fn stats(label: &str, runs: &mut [f64]) -> f64 {
    runs.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let mean = runs.iter().sum::<f64>() / runs.len() as f64;
    let median = runs[runs.len() / 2];
    println!("{label:<44} mean {mean:6.1} ms  median {median:6.1} ms  min {:6.1}  max {:6.1}", runs[0], runs[runs.len() - 1]);
    median
}

#[test]
#[ignore]
fn real_project_versions() {
    let root = root();
    let data = root.join("data");
    let conf = if cfg!(target_os = "macos") { root.join("home/Library/Application Support/glint") } else { root.join("config").join("glint") };
    std::fs::create_dir_all(&conf).unwrap();
    let env_root = data.display().to_string().replace('\\', "\\\\");
    std::fs::write(
        conf.join("config.conf"),
        format!("# glint config v1\nenv_root\t{env_root}\nenv_autostart\t0\napache_http\t18581\napache_https\t18943\nphp_port_base\t34000\n"),
    )
    .unwrap();

    // 8.3 and 8.4 by prefix: `install` takes the newest release of the series.
    let (code, out, _) = glint(&root, &["list", "php", "--available", "--json"]);
    assert_eq!(code, 0);
    let releases: Value = serde_json::from_str(&out).unwrap();
    let newest = |series: &str| {
        releases.as_array().unwrap().iter().filter_map(|r| r["version"].as_str()).find(|v| v.starts_with(&format!("{series}."))).unwrap().to_string()
    };
    let (v83, v84) = (newest("8.3"), newest("8.4"));
    for series in ["8.3", "8.4"] {
        assert_eq!(glint(&root, &["install", "php", series]).0, 0);
    }
    assert_eq!(glint(&root, &["install", "composer", "latest"]).0, 0);
    assert_eq!(glint(&root, &["use", "php", &v84]).0, 0);
    let bin = data.join("bin");
    let shim = |name: &str| bin.join(if cfg!(windows) { format!("{name}.cmd") } else { name.to_string() });
    let php_shim = std::fs::read_to_string(shim("php")).unwrap();
    println!("php shim: {php_shim}");
    assert!(php_shim.contains("env exec php --"), "{php_shim}");

    // Nested projects.
    let proj = root.join("proj");
    let _ = std::fs::remove_dir_all(&proj);
    let files: [(&str, &str); 6] = [
        ("p83/.php-version", "8.3\n"),
        ("p84/glint.json", "{\"php\": \"8.4\"}\n"),
        ("p84/old/.php-version", "8.3\n"),
        ("p82/.php-version", "8.2\n"),
        ("herd/herd.yml", "name: herd\nphp: '8.3'\n"),
        ("asdf/.tool-versions", "nodejs 22.1.0\nphp 8.3\n"),
    ];
    for (file, body) in files {
        let path = proj.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
    }
    let deep = proj.join("p83").join("src").join("deep");
    let plain = proj.join("plain");
    for dir in [&deep, &plain] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let php_v = |dir: &Path| {
        let out = run_in(&root, &shim("php"), &["-v"], dir);
        let (stdout, stderr) = text(&out);
        let first = stdout.lines().next().unwrap_or("").to_string();
        println!("{:<40} php -v -> {first}{}", dir.strip_prefix(&root).unwrap().display(), if stderr.is_empty() { String::new() } else { format!("  | stderr: {}", stderr.trim()) });
        assert!(out.status.success());
        (first, stderr)
    };
    for (dir, want) in [
        (proj.join("p83"), &v83),
        (deep.clone(), &v83),
        (proj.join("p84"), &v84),
        (proj.join("p84").join("old"), &v83),
        (proj.join("herd"), &v83),
        (proj.join("asdf"), &v83),
        (plain.clone(), &v84),
    ] {
        let (first, stderr) = php_v(&dir);
        assert!(first.starts_with(&format!("PHP {want} ")), "{} wants {want}: {first}", dir.display());
        assert_eq!(stderr, "");
    }
    let (first, stderr) = php_v(&proj.join("p82"));
    assert!(first.starts_with(&format!("PHP {v84} ")), "{first}");
    assert_eq!(stderr.trim(), format!("glint: .php-version wants 8.2, not installed; using {v84} (glint env install php 8.2)"));

    // Composer runs on the folder's PHP.
    let out = run_in(&root, &shim("composer"), &["-V", "-vvv", "--no-ansi"], &deep);
    let (stdout, stderr) = text(&out);
    let said = format!("{stdout}{stderr}");
    println!("composer -V in p83/src/deep: {}", said.trim().replace('\n', " | "));
    assert!(said.contains(&format!("PHP version {v83}")), "{said}");

    // Exit codes and stdin pass through.
    let out = run_in(&root, &shim("php"), &["-r", "exit(7);"], &plain);
    assert_eq!(out.status.code(), Some(7));
    let mut child = scoped(Command::new(shim("php")).args(["-r", "echo strtoupper(fgets(STDIN));"]).current_dir(&plain), &root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"hello from stdin\n").unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "HELLO FROM STDIN\n");
    println!("exit 7 and stdin pass through");

    ctrl_break(&root, &plain);

    // `up` installs nothing: it names what is missing, changes nothing and exits 1.
    let (_, help, _) = glint(&root, &["--help"]);
    assert!(["env up [<folder>]", "env down [<folder>]", "env init [<folder>]", "env exec <command>"].iter().all(|u| help.contains(u)), "{help}");
    let missing = proj.join("missing");
    std::fs::create_dir_all(&missing).unwrap();
    std::fs::write(missing.join("glint.json"), "{\"php\": \"8.2\", \"node\": \"22\", \"web\": \"nginx\"}").unwrap();
    let missing_arg = missing.display().to_string();
    let sites_before = std::fs::read_to_string(conf.join("sites.tsv")).unwrap_or_default();
    let (code, _, err) = glint(&root, &["up", &missing_arg]);
    assert_eq!(code, 1);
    for line in ["glint env install php 8.2", "glint env install node 22", "glint env install nginx latest"] {
        assert!(err.contains(line), "{err}");
    }
    assert_eq!(std::fs::read_to_string(conf.join("sites.tsv")).unwrap_or_default(), sites_before);
    assert_eq!(glint(&root, &["up", "--help"]).0, 0);
    assert_eq!(glint(&root, &["up", "a", "b"]).0, 2);
    // `init` from what the folder holds.
    let (code, out, _) = glint(&root, &["init", &proj.join("p84").display().to_string()]);
    assert_eq!(code, 0, "{out}");
    let written: Value = serde_json::from_str(&std::fs::read_to_string(proj.join("p84").join("glint.json")).unwrap()).unwrap();
    println!("init p84 -> {written}");
    assert_eq!((written["php"].as_str(), written["host"].as_str()), (Some("8.4"), Some("p84.test")));

    // Overhead: the shim before this change (straight to php) against the new one.
    let php84 = data.join("apps").join(format!("php-{v84}")).join(if cfg!(windows) { "php.exe" } else { "bin/php" });
    let old = root.join("old-shim");
    std::fs::create_dir_all(&old).unwrap();
    let old_shim = old.join(if cfg!(windows) { "php.cmd" } else { "php" });
    if cfg!(windows) {
        std::fs::write(&old_shim, format!("@\"{}\" %*\r\n", php84.display())).unwrap();
    } else {
        std::fs::write(&old_shim, format!("#!/bin/sh\nexec \"{}\" \"$@\"\n", php84.display())).unwrap();
        Command::new("chmod").arg("+x").arg(&old_shim).status().unwrap();
    }
    let (new_shim, p83, glint_exe) = (shim("php"), proj.join("p83"), PathBuf::from(env!("CARGO_BIN_EXE_glint")));
    let cases: [(&str, &Path, &[&str], &Path); 5] = [
        ("old shim (cmd -> php)", &old_shim, &["-v"], &plain),
        ("new shim, no version file (walk to the root)", &new_shim, &["-v"], &plain),
        ("new shim, .php-version in the folder", &new_shim, &["-v"], &p83),
        ("glint env exec php -- -v (no cmd)", &glint_exe, &["env", "exec", "php", "--", "-v"], &plain),
        ("php directly", &php84, &["-v"], &plain),
    ];
    // Interleaved rounds, so load from other processes hits every case alike.
    let mut runs = vec![Vec::new(); cases.len()];
    for round in 0..21 {
        for (i, (_, program, args, dir)) in cases.iter().enumerate() {
            let at = Instant::now();
            assert!(run_in(&root, program, args, dir).status.success());
            if round > 0 {
                runs[i].push(at.elapsed().as_secs_f64() * 1000.0);
            }
        }
    }
    println!("20 runs each of php -v:");
    let medians: Vec<f64> = cases.iter().zip(runs.iter_mut()).map(|(c, r)| stats(c.0, r)).collect();
    println!("overhead (median): {:.1} ms without a version file, {:.1} ms with one", medians[1] - medians[0], medians[2] - medians[0]);
}

/// Windows: Ctrl+Break to a new process group reaches php; glint waits for it and hands
/// back its exit code, and no php is left. (Ctrl+C cannot be sent to a group; both ignore
/// the same way.) Unix: glint execs, so the signal goes to php itself.
#[cfg(windows)]
fn ctrl_break(root: &Path, dir: &Path) {
    use std::os::windows::process::CommandExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn GenerateConsoleCtrlEvent(event: u32, group: u32) -> i32;
    }
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x200;
    let mut child = scoped(Command::new(env!("CARGO_BIN_EXE_glint")).args(["env", "exec", "php", "--", "-r", "sleep(60);"]).current_dir(dir), root)
        .creation_flags(CREATE_NEW_PROCESS_GROUP)
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    let at = Instant::now();
    if unsafe { GenerateConsoleCtrlEvent(1, child.id()) } == 0 {
        println!("no console to send Ctrl+Break on: skipped");
        let _ = child.kill();
        return;
    }
    let status = child.wait().unwrap();
    println!("Ctrl+Break: glint exited after {:?} with {:?}", at.elapsed(), status.code().map(|c| format!("{:#x}", c as u32)));
    assert!(at.elapsed() < Duration::from_secs(10), "php did not get the signal");
    assert_eq!(status.code().map(|c| c as u32), Some(0xC000_013A), "php's own Ctrl+Break exit code");
    let left = Command::new("powershell")
        .args(["-NoProfile", "-Command", "Get-Process php -ErrorAction SilentlyContinue | Where-Object { $_.Path -like \"$env:GLINT_UP_ROOT*\" } | Measure-Object | Select-Object -ExpandProperty Count"])
        .env("GLINT_UP_ROOT", root)
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&left.stdout).trim(), "0", "a php from the scratch root is still running");
}

#[cfg(not(windows))]
fn ctrl_break(root: &Path, dir: &Path) {
    let mut child = scoped(Command::new(env!("CARGO_BIN_EXE_glint")).args(["env", "exec", "php", "--", "-r", "sleep(60);"]).current_dir(dir), root)
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    Command::new("kill").args(["-INT", &child.id().to_string()]).status().unwrap();
    let status = child.wait().unwrap();
    use std::os::unix::process::ExitStatusExt;
    println!("SIGINT: {status:?}");
    assert!(status.signal() == Some(2) || status.code() == Some(130), "{status:?}");
}
