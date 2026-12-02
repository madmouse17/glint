//! CPU and memory per running service, summed over each process tree (Apache and the
//! PHP-CGI pools have children). OS APIs only: Toolhelp + GetProcessTimes on Windows,
//! `/proc` on Linux, libproc on macOS. Sampled on a worker thread at most every 2 s.
//!
//! CPU % is of the whole machine (all cores = 100 %), like Task Manager's Processes tab.

use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use eframe::egui;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Stat {
    /// Creation time in OS units; 0 where unknown.
    start: u64,
    cpu_ns: u64,
    rss: u64,
}

/// (CPU ns, resident bytes) of `root` and all its descendants. A "child" that started
/// before its parent sits on a reused parent pid (Windows) and is skipped.
fn tree_sum(root: u32, kids: &dyn Fn(u32) -> Vec<u32>, stat: &dyn Fn(u32) -> Option<Stat>) -> (u64, u64) {
    let (mut cpu, mut rss) = (0, 0);
    let mut seen = Vec::new();
    let mut stack = vec![(root, 0)];
    while let Some((pid, parent_start)) = stack.pop() {
        if seen.contains(&pid) || seen.len() > 4096 {
            continue;
        }
        seen.push(pid);
        let Some(s) = stat(pid) else { continue };
        if s.start < parent_start {
            continue;
        }
        cpu += s.cpu_ns;
        rss += s.rss;
        stack.extend(kids(pid).into_iter().map(|k| (k, s.start)));
    }
    (cpu, rss)
}

#[cfg_attr(target_os = "macos", allow(dead_code))]
fn children_in(pid: u32, table: &[(u32, u32)]) -> Vec<u32> {
    table.iter().filter(|&&(c, p)| p == pid && c != pid).map(|&(c, _)| c).collect()
}

/// `/proc/<pid>/stat` -> (ppid, utime+stime ticks, starttime ticks, rss pages).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_stat(text: &str) -> Option<(u32, u64, u64, u64)> {
    // `pid (comm) state ppid ...`; comm may hold spaces and parentheses.
    let f: Vec<&str> = text.rsplit_once(')')?.1.split_whitespace().collect();
    let n = |i: usize| f.get(i)?.parse::<u64>().ok();
    Some((n(1)? as u32, n(11)? + n(12)?, n(19)?, n(21)?))
}

#[cfg(windows)]
mod os {
    use super::Stat;
    use std::mem::{size_of, zeroed};

    #[repr(C)]
    struct Entry {
        size: u32,
        usage: u32,
        pid: u32,
        heap: usize,
        module: u32,
        threads: u32,
        ppid: u32,
        priority: i32,
        flags: u32,
        exe: [u16; 260],
    }

    #[repr(C)]
    struct Mem {
        cb: u32,
        faults: u32,
        peak_working_set: usize,
        working_set: usize,
        rest: [usize; 6],
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> isize;
        fn Process32FirstW(snap: isize, entry: *mut Entry) -> i32;
        fn Process32NextW(snap: isize, entry: *mut Entry) -> i32;
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> isize;
        // FILETIMEs (100 ns units) read as u64: same layout on little-endian targets.
        fn GetProcessTimes(h: isize, created: *mut u64, exited: *mut u64, kernel: *mut u64, user: *mut u64) -> i32;
        fn K32GetProcessMemoryInfo(h: isize, mem: *mut Mem, cb: u32) -> i32;
        fn CloseHandle(h: isize) -> i32;
    }

    /// (pid, parent pid) of every process.
    pub fn table() -> Vec<(u32, u32)> {
        let mut out = Vec::new();
        unsafe {
            let snap = CreateToolhelp32Snapshot(2 /* TH32CS_SNAPPROCESS */, 0);
            if snap == -1 {
                return out;
            }
            let mut e: Entry = zeroed();
            e.size = size_of::<Entry>() as u32;
            let mut ok = Process32FirstW(snap, &mut e);
            while ok != 0 {
                out.push((e.pid, e.ppid));
                ok = Process32NextW(snap, &mut e);
            }
            CloseHandle(snap);
        }
        out
    }

    pub fn children(pid: u32, table: &[(u32, u32)]) -> Vec<u32> {
        super::children_in(pid, table)
    }

    pub fn stat(pid: u32) -> Option<Stat> {
        unsafe {
            let h = OpenProcess(0x1000 /* PROCESS_QUERY_LIMITED_INFORMATION */, 0, pid);
            if h == 0 {
                return None;
            }
            let (mut created, mut exited, mut kernel, mut user) = (0, 0, 0, 0);
            let times = GetProcessTimes(h, &mut created, &mut exited, &mut kernel, &mut user) != 0;
            let mut mem: Mem = zeroed();
            mem.cb = size_of::<Mem>() as u32;
            let rss = if K32GetProcessMemoryInfo(h, &mut mem, mem.cb) != 0 { mem.working_set as u64 } else { 0 };
            CloseHandle(h);
            times.then_some(Stat { start: created, cpu_ns: (kernel + user) * 100, rss })
        }
    }
}

#[cfg(target_os = "linux")]
mod os {
    use super::Stat;
    use std::ffi::{c_int, c_long};

    extern "C" {
        fn sysconf(name: c_int) -> c_long;
    }

    pub fn table() -> Vec<(u32, u32)> {
        std::fs::read_dir("/proc")
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let pid = e.file_name().to_str()?.parse().ok()?;
                let text = std::fs::read_to_string(e.path().join("stat")).ok()?;
                Some((pid, super::parse_stat(&text)?.0))
            })
            .collect()
    }

    pub fn children(pid: u32, table: &[(u32, u32)]) -> Vec<u32> {
        super::children_in(pid, table)
    }

    pub fn stat(pid: u32) -> Option<Stat> {
        let (_, ticks, start, pages) = super::parse_stat(&std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)?;
        // _SC_CLK_TCK = 2, _SC_PAGESIZE = 30 on Linux.
        let (hz, page) = unsafe { (sysconf(2).max(1) as u64, sysconf(30).max(1) as u64) };
        Some(Stat { start, cpu_ns: ticks * (1_000_000_000 / hz), rss: pages * page })
    }
}

#[cfg(target_os = "macos")]
mod os {
    use super::Stat;
    use std::ffi::{c_int, c_void};
    use std::mem::{size_of, zeroed};

    /// `struct proc_taskinfo` (PROC_PIDTASKINFO).
    #[repr(C)]
    struct TaskInfo {
        virtual_size: u64,
        resident_size: u64,
        total_user: u64,
        total_system: u64,
        threads_user: u64,
        threads_system: u64,
        rest: [i32; 12],
    }

    #[repr(C)]
    struct Timebase {
        numer: u32,
        denom: u32,
    }

    extern "C" {
        fn proc_pidinfo(pid: c_int, flavor: c_int, arg: u64, buf: *mut c_void, size: c_int) -> c_int;
        fn proc_listchildpids(ppid: c_int, buf: *mut c_void, size: c_int) -> c_int;
        fn mach_timebase_info(info: *mut Timebase) -> c_int;
    }

    /// macOS asks per parent instead (`proc_listchildpids`).
    pub fn table() -> Vec<(u32, u32)> {
        Vec::new()
    }

    pub fn children(pid: u32, _: &[(u32, u32)]) -> Vec<u32> {
        let mut buf = vec![0 as c_int; 1024];
        let n = unsafe { proc_listchildpids(pid as c_int, buf.as_mut_ptr().cast(), (buf.len() * size_of::<c_int>()) as c_int) };
        buf.truncate(n.clamp(0, 1024) as usize);
        buf.into_iter().filter(|&p| p > 0).map(|p| p as u32).collect()
    }

    pub fn stat(pid: u32) -> Option<Stat> {
        unsafe {
            let mut t: TaskInfo = zeroed();
            let size = size_of::<TaskInfo>() as c_int;
            if proc_pidinfo(pid as c_int, 4 /* PROC_PIDTASKINFO */, 0, (&mut t as *mut TaskInfo).cast(), size) != size {
                return None;
            }
            // Task times are in mach absolute units (not ns on Apple silicon).
            let mut tb = Timebase { numer: 1, denom: 1 };
            mach_timebase_info(&mut tb);
            let ticks = u128::from(t.total_user + t.total_system);
            let cpu_ns = (ticks * u128::from(tb.numer) / u128::from(tb.denom.max(1))) as u64;
            Some(Stat { start: 0, cpu_ns, rss: t.resident_size })
        }
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
mod os {
    use super::Stat;
    pub fn table() -> Vec<(u32, u32)> {
        Vec::new()
    }
    pub fn children(_: u32, _: &[(u32, u32)]) -> Vec<u32> {
        Vec::new()
    }
    pub fn stat(_: u32) -> Option<Stat> {
        None
    }
}

/// Display name: the PHP-CGI pool `php-8.3-2` counts as `php-8.3`.
fn label(key: &str) -> &str {
    match key.rsplit_once('-') {
        Some((head, i)) if key.starts_with("php-") && head.contains('-') && i.parse::<u8>().is_ok() => head,
        _ => key,
    }
}

/// (label, CPU ns, resident bytes) per label, in the order of `roots`.
fn sample(roots: &[(String, u32)]) -> Vec<(String, u64, u64)> {
    let table = os::table();
    let mut out: Vec<(String, u64, u64)> = Vec::new();
    for (key, pid) in roots {
        let (cpu, rss) = tree_sum(*pid, &|p| os::children(p, &table), &os::stat);
        match out.iter_mut().find(|r| r.0 == label(key)) {
            Some(row) => {
                row.1 += cpu;
                row.2 += rss;
            }
            None => out.push((label(key).to_string(), cpu, rss)),
        }
    }
    out
}

pub struct Usage {
    pub name: String,
    /// `None` until a second sample gives a delta.
    pub cpu: Option<f32>,
    pub rss: u64,
}

type Batch = (Instant, Vec<(String, u64, u64)>);

#[derive(Default)]
pub struct Meter {
    rx: Option<Receiver<Batch>>,
    next: Option<Instant>,
    prev: HashMap<String, (Instant, u64)>,
    pub rows: Vec<Usage>,
}

impl Meter {
    /// Call on frames that show the numbers. Starts a sample every 2 s on a worker thread.
    pub fn poll(&mut self, ctx: &egui::Context, roots: Vec<(String, u32)>) {
        match self.rx.as_ref().map(Receiver::try_recv) {
            Some(Ok((at, totals))) => {
                self.rx = None;
                self.update(at, totals);
            }
            Some(Err(TryRecvError::Disconnected)) => self.rx = None,
            _ => {}
        }
        if roots.is_empty() {
            self.rows.clear();
            self.prev.clear();
            return;
        }
        let now = Instant::now();
        if self.rx.is_none() && self.next.is_none_or(|t| now >= t) {
            self.next = Some(now + Duration::from_secs(2));
            let (tx, rx) = channel();
            self.rx = Some(rx);
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let at = Instant::now();
                let _ = tx.send((at, sample(&roots)));
                ctx.request_repaint();
            });
        }
        ctx.request_repaint_after(Duration::from_secs(2));
    }

    fn update(&mut self, at: Instant, totals: Vec<(String, u64, u64)>) {
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
        let mut prev = HashMap::new();
        self.rows = totals
            .into_iter()
            .map(|(name, cpu_ns, rss)| {
                let cpu = self.prev.get(&name).and_then(|&(t, last)| {
                    let wall = at.duration_since(t).as_nanos() as f64;
                    (wall > 0.0).then(|| (cpu_ns.saturating_sub(last) as f64 / wall / cores * 100.0).min(100.0) as f32)
                });
                prev.insert(name.clone(), (at, cpu_ns));
                Usage { name, cpu, rss }
            })
            .collect();
        self.prev = prev;
    }
}

/// `48 MB`, `1.2 GB`.
pub fn bytes(n: u64) -> String {
    let mb = n as f64 / (1024.0 * 1024.0);
    if mb >= 1024.0 {
        format!("{:.1} GB", mb / 1024.0)
    } else {
        format!("{mb:.0} MB")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Child, Command, Stdio};

    #[test]
    fn tree_sum_walks_children_and_skips_reused_pids() {
        let table = [(10, 1), (11, 10), (12, 11), (13, 10), (14, 99)];
        let stat = |pid: u32| match pid {
            10 => Some(Stat { start: 5, cpu_ns: 100, rss: 1000 }),
            11 => Some(Stat { start: 6, cpu_ns: 10, rss: 100 }),
            12 => Some(Stat { start: 7, cpu_ns: 1, rss: 10 }),
            // Older than its "parent" 10: an orphan whose parent pid was reused.
            13 => Some(Stat { start: 1, cpu_ns: 5000, rss: 5000 }),
            _ => None,
        };
        assert_eq!(tree_sum(10, &|p| children_in(p, &table), &stat), (111, 1110));
        assert_eq!(tree_sum(14, &|p| children_in(p, &table), &stat), (0, 0));
        // A pid cycle terminates.
        let cycle = [(1, 2), (2, 1)];
        let one = |_| Some(Stat { start: 0, cpu_ns: 1, rss: 1 });
        assert_eq!(tree_sum(1, &|p| children_in(p, &cycle), &one), (2, 2));
    }

    #[test]
    fn stat_line_and_labels() {
        let line = "42 (php cgi (x)) S 7 42 42 0 -1 4194560 100 0 0 0 30 12 0 0 20 0 1 0 555 1000 2500 18446744073709551615";
        assert_eq!(parse_stat(line), Some((7, 42, 555, 2500)));
        assert_eq!(parse_stat("garbage"), None);
        assert_eq!(label("php-8.3-2"), "php-8.3");
        assert_eq!(label("php-8.3.10-0"), "php-8.3.10");
        assert_eq!(label("mysql-8.4"), "mysql-8.4");
        assert_eq!(label("apache"), "apache");
        assert_eq!(bytes(50 * 1024 * 1024), "50 MB");
        assert_eq!(bytes(3 * 1024 * 1024 * 1024 / 2), "1.5 GB");
    }

    #[test]
    fn meter_turns_cpu_deltas_into_percent() {
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as f32;
        let mut m = Meter::default();
        let t0 = Instant::now();
        m.update(t0, vec![(String::from("apache"), 0, 10)]);
        assert_eq!(m.rows[0].cpu, None);
        // One full core for one second.
        m.update(t0 + Duration::from_secs(1), vec![(String::from("apache"), 1_000_000_000, 10)]);
        let pct = m.rows[0].cpu.unwrap();
        assert!((pct - 100.0 / cores).abs() < 0.01, "{pct}");
    }

    const ROLE: &str = "GLINT_USAGE_TEST_ROLE";

    fn helper(role: &str) -> Child {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args(["--ignored", "--exact", "ui::usage::tests::helper_process", "--nocapture", "--test-threads=1"])
            .env(ROLE, role)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        super::super::env::platform::spawn_prep(&mut cmd);
        cmd.spawn().unwrap()
    }

    /// Not a test on its own: the child ("burn": spawns the grandchild, then spins) and the
    /// grandchild ("alloc": holds ~50 MB) of `real_tree_sums_child_and_grandchild`.
    #[test]
    #[ignore]
    fn helper_process() {
        let deadline = Instant::now() + Duration::from_secs(30);
        match std::env::var(ROLE).as_deref() {
            Ok("burn") => {
                let _grandchild = helper("alloc");
                let mut x = 0u64;
                while Instant::now() < deadline {
                    x = std::hint::black_box(x.wrapping_mul(31).wrapping_add(7));
                }
            }
            Ok("alloc") => {
                let block = std::hint::black_box(vec![1u8; 50 * 1024 * 1024]);
                while Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(200));
                }
                drop(block);
            }
            _ => {}
        }
    }

    #[test]
    #[ignore]
    fn real_tree_sums_child_and_grandchild() {
        let mut child = helper("burn");
        let root = child.id();
        let sum = || {
            let table = os::table();
            tree_sum(root, &|p| os::children(p, &table), &os::stat)
        };
        let wait = Instant::now() + Duration::from_secs(15);
        while sum().1 < 50 * 1024 * 1024 && Instant::now() < wait {
            std::thread::sleep(Duration::from_millis(200));
        }
        let own = os::stat(root).unwrap_or_default();
        let (cpu0, t0) = (sum().0, Instant::now());
        std::thread::sleep(Duration::from_millis(1500));
        let (cpu1, rss) = sum();
        let core_pct = cpu1.saturating_sub(cpu0) as f64 / t0.elapsed().as_nanos() as f64 * 100.0;
        // The grandchild has its own process group on Unix: stop it first, while it is ours.
        for pid in os::children(root, &os::table()) {
            super::super::env::platform::kill_tree(pid, true);
        }
        super::super::env::platform::kill_tree(root, true);
        let _ = child.kill();
        let _ = child.wait();
        println!("tree: {core_pct:.1}% of one core, {}; root alone: {}", bytes(rss), bytes(own.rss));
        assert!(core_pct > 50.0 && core_pct < 400.0, "burning child: {core_pct:.1}% of one core");
        assert!(rss >= 50 * 1024 * 1024 && rss > own.rss + 40 * 1024 * 1024, "grandchild memory missing: {}", bytes(rss));
    }
}
