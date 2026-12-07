//! Minimal `ls`: stdlib only, unix + windows fallback.
//! Supported: -a -A -l -h -r -t -S -R -d -1 --help.

#[cfg(unix)]
use std::collections::HashMap;
use std::env;
use std::ffi::OsString;
use std::fs::{self, Metadata};
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::LazyLock;
use std::time::UNIX_EPOCH;

#[cfg(feature = "gui")]
mod ui;

pub(crate) fn err_text(e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::NotFound => String::from("No such file or directory"),
        io::ErrorKind::PermissionDenied => String::from("Permission denied"),
        _ => e.to_string(),
    }
}

static PROG: LazyLock<String> = LazyLock::new(|| {
    env::args_os()
        .next()
        .and_then(|a| Path::new(&a).file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| String::from("glint"))
});

#[derive(Default)]
struct Opts {
    all: bool,
    almost_all: bool,
    long: bool,
    human: bool,
    reverse: bool,
    sort_time: bool,
    sort_size: bool,
    recursive: bool,
    dir_as_entry: bool,
    one_per_line: bool,
}

struct Entry {
    name: OsString,
    path: PathBuf,
    meta: Metadata,
    is_dir: bool,
}

/// True when this process is the only one on its console: Windows made the console for it,
/// as for a double-click, rather than it being run from a terminal. Frees that console.
#[cfg(all(windows, feature = "gui"))]
fn launched_from_explorer() -> bool {
    extern "system" {
        fn GetConsoleProcessList(list: *mut u32, count: u32) -> u32;
        fn FreeConsole() -> i32;
    }
    let mut pids = [0u32; 2];
    // SAFETY: the buffer holds the 2 entries passed as its length.
    let alone = unsafe { GetConsoleProcessList(pids.as_mut_ptr(), 2) } == 1;
    if alone {
        // SAFETY: no handles to the console are held yet.
        unsafe { FreeConsole() };
    }
    alone
}

#[cfg(all(not(windows), feature = "gui"))]
fn launched_from_explorer() -> bool {
    false
}

/// `glint env ...` is the stack CLI; only that exact first word. `glint ./env` and
/// `glint -- env` still list a file named `env`.
fn is_env_command(first: Option<&std::ffi::OsStr>) -> bool {
    first == Some(std::ffi::OsStr::new("env"))
}

fn main() -> ExitCode {
    if is_env_command(env::args_os().nth(1).as_deref()) {
        #[cfg(feature = "gui")]
        {
            ui::crash::install();
            // Debug builds only: lets tests/crash_log.rs prove the hook writes the log.
            #[cfg(debug_assertions)]
            if env::var_os("GLINT_TEST_PANIC").is_some() {
                panic!("GLINT_TEST_PANIC set");
            }
            let rest: Vec<String> = env::args_os().skip(2).map(|a| a.to_string_lossy().into_owned()).collect();
            return ExitCode::from(ui::env::cli::run(&rest));
        }
        #[cfg(not(feature = "gui"))]
        {
            eprintln!("{}: built without env support", *PROG);
            return ExitCode::from(1);
        }
    }
    #[cfg(feature = "gui")]
    {
        let mut args = env::args_os().skip(1);
        let first = args.next();
        // Double-clicked in Explorer: no console of its own to print a listing into, so open
        // the window (and drop the console Windows opened for it) instead of flashing an `ls`.
        let first = match first {
            None if launched_from_explorer() => Some(OsString::from("--ui")),
            other => other,
        };
        match first.as_deref() {
            Some(flag) if flag == std::ffi::OsStr::new("--apply-hosts") => {
                return match args.next() {
                    Some(file) => {
                        ExitCode::from(ui::env::hosts::apply_from_file(Path::new(&file)) as u8)
                    }
                    None => {
                        eprintln!("{}: --apply-hosts needs a file", *PROG);
                        ExitCode::from(2)
                    }
                };
            }
            Some(flag) if flag == std::ffi::OsStr::new("--ui") => {
                // A Start menu shortcut or the login entry also gives glint a console of its own:
                // drop it, so no empty console window stays open beside the app.
                launched_from_explorer();
                ui::crash::install();
                // `--tray`: launched at login, start hidden in the tray (or minimized).
                let (flags, rest): (Vec<OsString>, Vec<OsString>) = args.partition(|a| a == "--tray");
                let start = rest.into_iter().next().map(PathBuf::from);
                return match ui::run(start, !flags.is_empty()) {
                    Ok(()) => ExitCode::SUCCESS,
                    Err(e) => {
                        eprintln!("{}: ui: {}", *PROG, e);
                        ExitCode::from(2)
                    }
                };
            }
            _ => {}
        }
    }

    let mut opts = Opts::default();
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut opts_done = false;

    for arg in env::args_os().skip(1) {
        if !opts_done {
            if arg == "--" {
                opts_done = true;
                continue;
            }
            if let Some(s) = arg.to_str() {
                if s.starts_with('-') && s.len() > 1 {
                    if s == "--help" {
                        print_help();
                        return ExitCode::SUCCESS;
                    }
                    if s == "--version" {
                        println!("glint {}", env!("CARGO_PKG_VERSION"));
                        return ExitCode::SUCCESS;
                    }
                    if s.starts_with("--") {
                        eprintln!("{}: unrecognized option '{}'", *PROG, s);
                        return ExitCode::from(2);
                    }
                    for c in s[1..].chars() {
                        match c {
                            'a' => opts.all = true,
                            'A' => opts.almost_all = true,
                            'l' => opts.long = true,
                            'h' => opts.human = true,
                            'r' => opts.reverse = true,
                            't' => opts.sort_time = true,
                            'S' => opts.sort_size = true,
                            'R' => opts.recursive = true,
                            'd' => opts.dir_as_entry = true,
                            '1' => opts.one_per_line = true,
                            _ => {
                                eprintln!("{}: invalid option -- '{}'", *PROG, c);
                                return ExitCode::from(2);
                            }
                        }
                    }
                    continue;
                }
            }
        }
        paths.push(PathBuf::from(arg));
    }

    if opts.all {
        opts.almost_all = false;
    }
    if paths.is_empty() {
        paths.push(PathBuf::from("."));
    }

    let mut failed = false;
    let multiple = paths.len() > 1;
    let mut first = true;
    for path in &paths {
        let is_dir = fs::metadata(path).map(|m| m.is_dir()).unwrap_or(false);
        if (multiple || opts.recursive) && is_dir && !opts.dir_as_entry {
            if !first {
                println!();
            }
            println!("{}:", path.display());
        }
        first = false;
        if let Err(e) = list(path, &opts) {
            eprintln!("{}: cannot access '{}': {}", *PROG, path.display(), err_text(&e));
            failed = true;
        }
    }

    if failed {
        ExitCode::from(2)
    } else {
        ExitCode::SUCCESS
    }
}

fn print_help() {
    println!("Usage: {} [OPTION]... [FILE]...", *PROG);
    println!("  -a  include entries starting with .");
    println!("  -A  like -a, but omit . and ..");
    println!("  -l  long format");
    println!("  -h  human-readable sizes with -l");
    println!("  -r  reverse order");
    println!("  -t  sort by modification time, newest first");
    println!("  -S  sort by size, largest first");
    println!("  -R  recurse into directories");
    println!("  -d  list directories as entries");
    println!("  -1  one entry per line");
    println!("  --version   print glint's version");
    #[cfg(feature = "gui")]
    println!("  --ui [DIR]  open the native desktop UI (--tray: start hidden in the tray)");
    #[cfg(feature = "gui")]
    println!("  env ...     manage the dev stack (glint env --help); ./env lists a file named env");
}

fn list(path: &Path, opts: &Opts) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() || opts.dir_as_entry {
        let name = path.as_os_str().to_os_string();
        let e = mk_entry(path.to_path_buf(), name, meta);
        let mut v = vec![e];
        sort_entries(&mut v, opts);
        print_entries(&v, opts);
        return Ok(());
    }

    let mut entries = read_entries(path, opts)?;
    sort_entries(&mut entries, opts);
    if opts.long {
        let total: u64 = entries.iter().map(|e| blocks(&e.meta)).sum();
        if opts.human {
            println!("total {}", human_size(total * 512));
        } else {
            println!("total {}", total / 2);
        }
    }
    print_entries(&entries, opts);

    if opts.recursive {
        let mut dirs: Vec<Entry> = entries.into_iter().filter(|e| e.is_dir && e.name != "." && e.name != "..").collect();
        sort_entries(&mut dirs, opts);
        for d in dirs {
            println!();
            println!("{}:", d.path.display());
            if let Err(e) = list(&d.path, opts) {
                eprintln!("{}: cannot open directory '{}': {}", *PROG, d.path.display(), err_text(&e));
            }
        }
    }
    Ok(())
}

fn mk_entry(path: PathBuf, name: OsString, meta: Metadata) -> Entry {
    let is_dir = meta.is_dir();
    Entry { name, path, meta, is_dir }
}

fn read_entries(path: &Path, opts: &Opts) -> io::Result<Vec<Entry>> {
    let mut out = Vec::new();
    if opts.all {
        out.push(mk_entry(path.join("."), OsString::from("."), fs::symlink_metadata(path)?));
        if let Some(parent) = path.parent() {
            let dotdot = if parent.as_os_str().is_empty() { Path::new(".") } else { parent };
            if let Ok(m) = fs::symlink_metadata(dotdot) {
                out.push(mk_entry(dotdot.to_path_buf(), OsString::from(".."), m));
            }
        }
    }
    for ent in fs::read_dir(path)? {
        let ent = ent?;
        let name = ent.file_name();
        if is_hidden(&name) && !opts.all && !opts.almost_all {
            continue;
        }
        if name == "." || name == ".." {
            continue;
        }
        let p = ent.path();
        match fs::symlink_metadata(&p) {
            Ok(m) => out.push(mk_entry(p, name, m)),
            Err(e) => eprintln!("{}: cannot access '{}': {}", *PROG, p.display(), err_text(&e)),
        }
    }
    Ok(out)
}

fn is_hidden(name: &OsString) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        name.as_bytes().first() == Some(&b'.')
    }
    #[cfg(not(unix))]
    {
        name.to_string_lossy().starts_with('.')
    }
}

fn name_cmp(a: &OsString, b: &OsString) -> std::cmp::Ordering {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        a.as_bytes().cmp(b.as_bytes())
    }
    #[cfg(not(unix))]
    {
        a.to_string_lossy().cmp(&b.to_string_lossy())
    }
}

fn sort_entries(entries: &mut [Entry], opts: &Opts) {
    entries.sort_by(|a, b| {
        let mut o = name_cmp(&a.name, &b.name);
        if opts.sort_time {
            o = mtime_nanos(&a.meta).cmp(&mtime_nanos(&b.meta)).reverse();
        } else if opts.sort_size {
            o = a.meta.len().cmp(&b.meta.len()).reverse();
        }
        if o == std::cmp::Ordering::Equal {
            o = name_cmp(&a.name, &b.name);
        }
        o
    });
    if opts.reverse {
        entries.reverse();
    }
}

fn mtime_nanos(m: &Metadata) -> u128 {
    m.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

fn mtime(m: &Metadata) -> u64 {
    m.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn print_entries(entries: &[Entry], opts: &Opts) {
    if opts.long {
        let rows: Vec<Row> = entries.iter().map(|e| Row::new(e, opts.human)).collect();
        let mut w = [0usize; 6];
        for r in &rows {
            for i in 0..6 {
                w[i] = w[i].max(r.cols[i].len());
            }
        }
        let mut out = io::BufWriter::new(io::stdout().lock());
        for (e, r) in entries.iter().zip(rows.iter()) {
            let _ = writeln!(
                out,
                "{:<modew$} {:>nlink$} {:<userw$} {:<groupw$} {:>size$} {} {}{}",
                r.cols[0],
                r.cols[1],
                r.cols[2],
                r.cols[3],
                r.cols[4],
                r.cols[5],
                e.name.to_string_lossy(),
                link_target(e),
                modew = w[0],
                nlink = w[1],
                userw = w[2],
                groupw = w[3],
                size = w[4]
            );
        }
        let _ = out.flush();
        return;
    }
    let tty = io::stdout().is_terminal();
    if tty && !opts.one_per_line && entries.len() > 1 {
        print_columns(entries);
        return;
    }
    let mut out = io::BufWriter::new(io::stdout().lock());
    for e in entries {
        let _ = writeln!(out, "{}", e.name.to_string_lossy());
    }
    let _ = out.flush();
}

struct Row {
    cols: [String; 6],
}

impl Row {
    fn new(e: &Entry, human: bool) -> Row {
        let m = &e.meta;
        let mode = mode_string(m, acl_plus(&e.path));
        let nlink = nlink(m);
        let (user, group) = owner(m);
        let size = if human { human_size(m.len()) } else { m.len().to_string() };
        let when = format_time(mtime(m));
        Row { cols: [mode, nlink.to_string(), user, group, size, when] }
    }
}

fn link_target(e: &Entry) -> String {
    if e.meta.file_type().is_symlink() {
        if let Ok(t) = fs::read_link(&e.path) {
            return format!(" -> {}", t.display());
        }
    }
    String::new()
}

fn print_columns(entries: &[Entry]) {
    let names: Vec<String> = entries.iter().map(|e| e.name.to_string_lossy().into_owned()).collect();
    let widest = names.iter().map(|n| n.chars().count()).max().unwrap_or(0);
    let term: usize = env::var("COLUMNS").ok().and_then(|v| v.parse().ok()).unwrap_or(80);
    let colw = widest + 2;
    let ncols = term.saturating_sub(2).checked_div(colw).unwrap_or(1).max(1);
    let nrows = (names.len() + ncols - 1) / ncols;
    let mut out = io::BufWriter::new(io::stdout().lock());
    for r in 0..nrows {
        for c in 0..ncols {
            let i = c * nrows + r;
            if i < names.len() {
                if c + 1 < ncols && i + nrows < names.len() {
                    let _ = write!(out, "{:<width$}", names[i], width = colw);
                } else {
                    let _ = write!(out, "{}", names[i]);
                }
            }
        }
        let _ = writeln!(out);
    }
}

#[cfg(unix)]
pub(crate) fn blocks(m: &Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    m.blocks()
}
#[cfg(not(unix))]
pub(crate) fn blocks(m: &Metadata) -> u64 {
    // shortcut: assumes 4 KiB NTFS clusters and ignores compression/sparse files.
    if m.is_file() { m.len().div_ceil(4096) * 8 } else { 0 }
}

#[cfg(unix)]
pub(crate) fn nlink(m: &Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    m.nlink()
}
#[cfg(not(unix))]
pub(crate) fn nlink(_: &Metadata) -> u64 {
    1
}

#[cfg(any(target_os = "linux", target_os = "android"))]
pub(crate) fn acl_plus(path: &Path) -> bool {
    use std::ffi::CString;
    use std::os::raw::c_char;
    use std::os::unix::ffi::OsStrExt;
    extern "C" {
        fn listxattr(path: *const c_char, list: *mut c_char, size: usize) -> isize;
    }
    let Ok(p) = CString::new(path.as_os_str().as_bytes()) else { return false };
    unsafe { listxattr(p.as_ptr(), std::ptr::null_mut(), 0) > 0 }
}
#[cfg(target_os = "macos")]
pub(crate) fn acl_plus(path: &Path) -> bool {
    use std::ffi::CString;
    use std::os::raw::c_char;
    use std::os::unix::ffi::OsStrExt;
    extern "C" {
        fn listxattr(path: *const c_char, list: *mut c_char, size: usize, options: i32) -> isize;
    }
    let Ok(p) = CString::new(path.as_os_str().as_bytes()) else { return false };
    unsafe { listxattr(p.as_ptr(), std::ptr::null_mut(), 0, 0) > 0 }
}
#[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos")))]
pub(crate) fn acl_plus(_: &Path) -> bool {
    false
}

#[cfg(unix)]
pub(crate) fn mode_string(m: &Metadata, plus: bool) -> String {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let ft = m.file_type();
    let kind = if ft.is_dir() {
        'd'
    } else if ft.is_symlink() {
        'l'
    } else if ft.is_char_device() {
        'c'
    } else if ft.is_block_device() {
        'b'
    } else if ft.is_fifo() {
        'p'
    } else if ft.is_socket() {
        's'
    } else {
        '-'
    };
    let mode = m.mode();
    let mut s = String::with_capacity(10);
    s.push(kind);
    for shift in [6, 3, 0] {
        let bits = (mode >> shift) & 7;
        s.push(if bits & 4 != 0 { 'r' } else { '-' });
        s.push(if bits & 2 != 0 { 'w' } else { '-' });
        s.push(if bits & 1 != 0 { 'x' } else { '-' });
    }
    let mut cs: Vec<char> = s.chars().collect();
    if mode & 0o4000 != 0 {
        cs[3] = if cs[3] == 'x' { 's' } else { 'S' };
    }
    if mode & 0o2000 != 0 {
        cs[6] = if cs[6] == 'x' { 's' } else { 'S' };
    }
    if mode & 0o1000 != 0 {
        cs[9] = if cs[9] == 'x' { 't' } else { 'T' };
    }
    let mut s: String = cs.into_iter().collect();
    if plus { s.push('+'); }
    s
}
#[cfg(not(unix))]
pub(crate) fn mode_string(m: &Metadata, _plus: bool) -> String {
    let kind = if m.file_type().is_symlink() { 'l' } else if m.is_dir() { 'd' } else { '-' };
    let w = if m.permissions().readonly() { '-' } else { 'w' };
    let x = if m.is_dir() { 'x' } else { '-' };
    format!("{kind}r{w}{x}r{w}{x}r{w}{x}")
}

#[cfg(unix)]
pub(crate) fn owner(m: &Metadata) -> (String, String) {
    use std::os::unix::fs::MetadataExt;
    (user_name(m.uid()), group_name(m.gid()))
}
#[cfg(not(unix))]
pub(crate) fn owner(_: &Metadata) -> (String, String) {
    ("-".to_string(), "-".to_string())
}

#[cfg(unix)]
fn user_name(uid: u32) -> String {
    static CACHE: LazyLock<HashMap<u32, String>> = LazyLock::new(|| parse_id_file("/etc/passwd"));
    CACHE.get(&uid).cloned().unwrap_or_else(|| uid.to_string())
}

#[cfg(unix)]
fn group_name(gid: u32) -> String {
    static CACHE: LazyLock<HashMap<u32, String>> = LazyLock::new(|| parse_id_file("/etc/group"));
    CACHE.get(&gid).cloned().unwrap_or_else(|| gid.to_string())
}

#[cfg(unix)]
fn parse_id_file(path: &str) -> HashMap<u32, String> {
    let mut map = HashMap::new();
    if let Ok(text) = fs::read_to_string(path) {
        for line in text.lines() {
            let mut parts = line.split(':');
            let (Some(name), Some(id)) = (parts.next(), parts.nth(1)) else { continue };
            if let Ok(id) = id.parse::<u32>() {
                map.insert(id, name.to_string());
            }
        }
    }
    map
}

pub(crate) fn human_size(n: u64) -> String {
    const UNITS: [&str; 6] = ["", "K", "M", "G", "T", "P"];
    if n < 1024 {
        return n.to_string();
    }
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i + 1 < UNITS.len() {
        v /= 1024.0;
        i += 1;
    }
    if v < 10.0 {
        let t = (v * 10.0).ceil() / 10.0;
        if t < 10.0 {
            format!("{:.1}{}", t, UNITS[i])
        } else {
            format!("{:.0}{}", t, UNITS[i])
        }
    } else {
        format!("{:.0}{}", v.ceil(), UNITS[i])
    }
}

pub(crate) fn format_time(secs: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format_time_at(secs, now)
}

fn format_time_at(secs: u64, now: u64) -> String {
    const SIX_MONTHS: u64 = 15_778_476;
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (y, m, d) = civil_from_days(days);
    let mon = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"]
        [(m - 1) as usize];
    if secs <= now.saturating_add(3600) && secs >= now.saturating_sub(SIX_MONTHS) {
        format!("{} {:>2} {:02}:{:02}", mon, d, rem / 3600, (rem % 3600) / 60)
    } else {
        format!("{} {:>2}  {:04}", mon, d, y)
    }
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(human_size(0), "0");
        assert_eq!(human_size(1023), "1023");
        assert_eq!(human_size(1024), "1.0K");
        assert_eq!(human_size(1536), "1.5K");
        assert_eq!(human_size(10 * 1024), "10K");
        assert_eq!(human_size(1024 * 1024), "1.0M");
    }

    #[test]
    fn env_word_only_first_and_exact() {
        use std::ffi::OsStr;
        assert!(is_env_command(Some(OsStr::new("env"))));
        for other in ["./env", "-la", "--", "envs", "ENV", "env/"] {
            assert!(!is_env_command(Some(OsStr::new(other))), "{other}");
        }
        assert!(!is_env_command(None));
    }

    #[test]
    fn dates() {
        assert_eq!(format_time_at(0, 1_700_000_000), "Jan  1  1970");
        assert_eq!(format_time_at(1_700_000_000, 1_700_000_100), "Nov 14 22:13");
        assert_eq!(format_time_at(1_700_000_000, 2_000_000_000), "Nov 14  2023");
        assert_eq!(format_time_at(951_782_400, 1_700_000_000), "Feb 29  2000");
    }

    #[cfg(unix)]
    #[test]
    fn modes() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("rust-ls-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let f = dir.join("x");
        fs::write(&f, b"a").unwrap();
        fs::set_permissions(&f, fs::Permissions::from_mode(0o4755)).unwrap();
        let m = fs::symlink_metadata(&f).unwrap();
        assert_eq!(mode_string(&m, false), "-rwsr-xr-x");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn modes() {
        let dir = std::env::temp_dir().join(format!("rust-ls-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let f = dir.join("x");
        fs::write(&f, b"a").unwrap();
        assert_eq!(mode_string(&fs::symlink_metadata(&f).unwrap(), false), "-rw-rw-rw-");
        assert_eq!(mode_string(&fs::symlink_metadata(&dir).unwrap(), false), "drwxrwxrwx");
        let mut perm = fs::metadata(&f).unwrap().permissions();
        perm.set_readonly(true);
        fs::set_permissions(&f, perm.clone()).unwrap();
        assert_eq!(mode_string(&fs::symlink_metadata(&f).unwrap(), false), "-r--r--r--");
        perm.set_readonly(false);
        fs::set_permissions(&f, perm).unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }
}
