//! Hosts DBX's native window inside the Database page: `SetParent` on Windows, `XReparentWindow` on X11.
//! Wayland and macOS do not let one app host another app's window, so DBX keeps its own window there.
//!
//! A record file (pid, executable, window) outlives a glint crash. A hard kill destroys DBX's
//! embedded window with glint's, and DBX is single-instance, so the next glint must find that
//! DBX instead of starting another one that would quit at once.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, Once, OnceLock};
use std::time::{Duration, Instant};

/// How long to wait for a freshly started DBX to show its window.
const FIND_TIMEOUT: Duration = Duration::from_secs(15);
/// Missed watchdog pings (about one per second) before an unresponsive DBX is detached.
const HUNG_AFTER: u32 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Not started from this glint session.
    Idle,
    /// Started; waiting for its window so it can be embedded.
    Starting,
    Embedded,
    /// Running in its own top-level window (detached, unsupported, or embedding off).
    OwnWindow,
    /// A DBX is running without any window (left behind by a glint that was killed).
    Orphaned,
}

enum Proc {
    Child(Child),
    /// Started by an earlier glint (or by hand) and picked up by this one.
    Adopted(u32),
}

impl Proc {
    fn id(&self) -> u32 {
        match self {
            Self::Child(c) => c.id(),
            Self::Adopted(pid) => *pid,
        }
    }

    fn exited(&mut self) -> bool {
        match self {
            Self::Child(c) => !matches!(c.try_wait(), Ok(None)),
            Self::Adopted(pid) => !sys::alive(*pid),
        }
    }
}

/// A windowless DBX. `ours`: it is the one in glint's record, so "Restart DBX" may stop it.
#[derive(Clone, Copy, Debug)]
struct Orphan {
    pid: u32,
    ours: bool,
}

/// The record file: which DBX glint runs, and what to restore if glint dies while it is embedded.
#[derive(Clone, Debug, Default, PartialEq)]
struct Record {
    pid: u32,
    exe: PathBuf,
    win: u64,
    saved: String,
}

impl Record {
    fn to_text(&self) -> String {
        format!("pid\t{}\nexe\t{}\nwin\t{}\nsaved\t{}\n", self.pid, self.exe.display(), self.win, self.saved)
    }

    fn parse(text: &str) -> Option<Self> {
        let mut r = Self::default();
        for line in text.lines() {
            let Some((key, value)) = line.trim_end_matches('\r').split_once('\t') else { continue };
            match key {
                "pid" => r.pid = value.trim().parse().ok()?,
                "exe" => r.exe = PathBuf::from(value),
                "win" => r.win = value.trim().parse().unwrap_or(0),
                "saved" => r.saved = value.to_string(),
                _ => {}
            }
        }
        (r.pid != 0 && !r.exe.as_os_str().is_empty()).then_some(r)
    }
}

/// Pings DBX's window from its own thread, so a hung DBX never blocks glint's UI thread.
struct Watchdog {
    stop: Arc<AtomicBool>,
    misses: Arc<AtomicU32>,
}

impl Watchdog {
    fn start(win: sys::Win) -> Self {
        let (stop, misses) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU32::new(0)));
        let (s, m) = (stop.clone(), misses.clone());
        let _ = std::thread::Builder::new().name("dbx-watchdog".into()).spawn(move || {
            while !s.load(Ordering::Relaxed) {
                if sys::responds(win, 500) {
                    m.store(0, Ordering::Relaxed);
                } else {
                    m.fetch_add(1, Ordering::Relaxed);
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        });
        Self { stop, misses }
    }

    fn misses(&self) -> u32 {
        self.misses.load(Ordering::Relaxed)
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
pub struct Dbx {
    proc: Option<Proc>,
    win: Option<sys::Win>,
    host: Option<sys::Win>,
    /// Some while DBX is re-parented into glint; holds what `detach` restores.
    saved: Option<sys::Saved>,
    /// The user chose "Detach"; cleared by "Reattach" and by a new launch.
    detached: bool,
    shown: bool,
    /// Slot and the glint popups cut out of it, as last applied.
    placed: Option<([i32; 4], Vec<[i32; 4]>)>,
    started: Option<Instant>,
    last_search: Option<Instant>,
    /// Show an adopted hidden window once if it is not going to be embedded.
    reveal: bool,
    /// Embedded while still hidden: DBX shows it once its page is ready (no black box).
    pending: bool,
    record: Option<PathBuf>,
    exe: Option<PathBuf>,
    orphan: Option<Orphan>,
    watchdog: Option<Watchdog>,
    /// Why DBX is not running any more ("DBX closed"), or what happened to it.
    pub note: Option<String>,
}

/// `None` when this session can embed; else the reason DBX opens in its own window.
pub fn unsupported() -> Option<&'static str> {
    sys::supported().err()
}

/// Can popups be cut out of the embedded window? Elsewhere toasts move off DBX's area.
pub fn cuts_holes() -> bool {
    cfg!(windows)
}

static WAKER: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// How window events (hotkeys, DBX moving itself) ask glint for a frame.
pub fn set_waker(wake: impl Fn() + Send + Sync + 'static) {
    let _ = WAKER.set(Box::new(wake));
}

#[cfg_attr(not(windows), allow(dead_code))]
fn wake() {
    if let Some(wake) = WAKER.get() {
        wake();
    }
}

/// glint shortcuts pressed while DBX had the keyboard: (Ctrl+B, Ctrl+Q).
pub fn take_hotkeys() -> (bool, bool) {
    sys::take_hotkeys()
}

fn canonical(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Is `pid` still running `exe`? Guards every kill against a recycled pid.
fn runs(pid: u32, exe: &Path) -> bool {
    let Some(actual) = sys::exe_of(pid) else { return false };
    let (a, b) = (canonical(&actual), canonical(exe));
    if cfg!(windows) {
        a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
    } else {
        a == b
    }
}

impl Dbx {
    /// `record`: the file that remembers the running DBX across glint sessions.
    pub fn new(record: PathBuf) -> Self {
        Self { record: Some(record), ..Self::default() }
    }

    pub fn running(&self) -> bool {
        self.proc.is_some()
    }

    pub fn state(&self, embed: bool) -> State {
        match (&self.proc, self.saved, self.win) {
            (None, _, _) if self.orphan.is_some() => State::Orphaned,
            (None, _, _) => State::Idle,
            (Some(_), Some(_), _) if self.pending => State::Starting,
            (Some(_), Some(_), _) => State::Embedded,
            (Some(_), None, None)
                if self.wants(embed) && self.started.is_some_and(|t| t.elapsed() < FIND_TIMEOUT) =>
            {
                State::Starting
            }
            _ => State::OwnWindow,
        }
    }

    pub fn detached(&self) -> bool {
        self.detached
    }

    /// Text for the Orphaned state; `true` when "Restart DBX" may stop that process.
    pub fn orphan(&self) -> Option<(String, bool)> {
        self.orphan.map(|o| {
            let text = if o.ours {
                format!("DBX (pid {}) is still running from the last session, but its window is gone. Restart DBX to get it back.", o.pid)
            } else {
                format!("Another DBX (pid {}) is already running without a window. Quit it from its tray icon, then launch DBX.", o.pid)
            };
            (text, o.ours)
        })
    }

    fn wants(&self, embed: bool) -> bool {
        embed && !self.detached && unsupported().is_none()
    }

    /// Forgets the running DBX; keeps the host window, record path and notes.
    fn reset(&mut self) {
        let (host, record) = (self.host, self.record.take());
        *self = Self { host, record, ..Self::default() };
    }

    fn write_record(&self) {
        let (Some(path), Some(proc), Some(exe)) = (&self.record, &self.proc, &self.exe) else { return };
        let rec = Record {
            pid: proc.id(),
            exe: exe.clone(),
            win: self.win.map_or(0, |w| w as u64),
            saved: self.saved.map(sys::encode).unwrap_or_default(),
        };
        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let _ = fs::write(path, rec.to_text());
    }

    fn clear_record(&self) {
        if let Some(path) = &self.record {
            let _ = fs::remove_file(path);
        }
    }

    fn read_record(&self) -> Option<Record> {
        Record::parse(&fs::read_to_string(self.record.as_ref()?).ok()?)
    }

    /// Picks up the DBX that an earlier glint left running. Returns what to tell the user.
    pub fn recover(&mut self) -> Option<&'static str> {
        if self.proc.is_some() {
            return None;
        }
        let rec = self.read_record()?;
        if !sys::alive(rec.pid) || !runs(rec.pid, &rec.exe) {
            self.clear_record();
            return None;
        }
        Some(self.adopt(rec.pid, rec.exe, true, sys::decode(&rec.saved)))
    }

    fn adopt(&mut self, pid: u32, exe: PathBuf, ours: bool, saved: Option<sys::Saved>) -> &'static str {
        self.reset();
        match sys::find(pid) {
            Some(win) => {
                // A window still styled as glint's child gets its own frame back first.
                sys::restore(win, saved);
                self.proc = Some(Proc::Adopted(pid));
                self.exe = Some(exe);
                self.win = Some(win);
                self.started = Some(Instant::now());
                self.reveal = true;
                // Recorded even when glint did not start it: glint is about to embed it, and a
                // glint crash would leave it without a window just the same.
                self.write_record();
                "Found the DBX that was already running"
            }
            None => {
                self.orphan = Some(Orphan { pid, ours });
                "DBX is running without a window"
            }
        }
    }

    /// Starts DBX, unless glint's DBX from an earlier session still runs: DBX allows one
    /// instance, so that one is shown (or offered for a restart) instead. Returns the toast.
    pub fn launch(&mut self, mut cmd: Command) -> Result<&'static str, String> {
        if self.proc.is_some() {
            return Err(String::from("DBX is already running"));
        }
        if let Some(found) = self.recover() {
            return Ok(found);
        }
        let exe = canonical(Path::new(cmd.get_program()));
        let child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Could not launch DBX: {e}"))?;
        self.reset();
        self.proc = Some(Proc::Child(child));
        self.exe = Some(exe);
        self.started = Some(Instant::now());
        self.write_record();
        Ok("DBX launched")
    }

    /// "Restart DBX" in the Orphaned state: stops that windowless DBX, only when it is the
    /// recorded one and still runs the recorded executable. The caller launches DBX next.
    pub fn stop_orphan(&mut self) -> Result<(), String> {
        let Some(orphan) = self.orphan.filter(|o| o.ours) else {
            return Err(String::from("That DBX was not started by glint; quit it from its tray icon"));
        };
        let Some(rec) = self.read_record().filter(|r| r.pid == orphan.pid && runs(r.pid, &r.exe)) else {
            // Gone already, or the pid now belongs to another program: nothing to stop.
            self.orphan = None;
            self.clear_record();
            return Ok(());
        };
        if !sys::terminate(rec.pid) {
            return Err(format!("Could not stop DBX (pid {})", rec.pid));
        }
        self.orphan = None;
        self.clear_record();
        Ok(())
    }

    /// A launched DBX quit before showing a window: DBX's single-instance guard handed over to
    /// a DBX of the same executable that glint did not record. Show that one, if it has a window.
    fn find_other(&mut self, exe: &Path, exited: u32) {
        // DBX runs helper processes from its own executable (a backup worker): prefer the one
        // with a window, else the one whose parent is not a DBX itself.
        let same: Vec<(u32, u32)> = sys::processes().into_iter().filter(|&(pid, _)| pid != exited && runs(pid, exe)).collect();
        let other = same
            .iter()
            .find(|(pid, _)| sys::find(*pid).is_some())
            .or_else(|| same.iter().find(|(_, ppid)| !same.iter().any(|(pid, _)| pid == ppid)))
            .map(|(pid, _)| *pid);
        self.note = Some(match other {
            Some(pid) => {
                let text = self.adopt(pid, exe.to_path_buf(), false, None);
                if self.orphan.is_some() {
                    self.orphan().map(|(t, _)| t).unwrap_or_default()
                } else {
                    String::from(text)
                }
            }
            None => String::from("DBX exited before showing a window"),
        });
    }

    /// Runs every frame. `slot` is the page area in physical pixels of glint's client area,
    /// `None` while another page is shown; `holes` are glint popups over it (same units).
    pub fn tick(&mut self, slot: Option<[i32; 4]>, holes: &[[i32; 4]], embed: bool) {
        if let Some(orphan) = self.orphan.filter(|o| self.proc.is_none() && !sys::alive(o.pid)) {
            if orphan.ours {
                self.clear_record();
            }
            self.orphan = None;
            self.note = Some(String::from("DBX closed. Launch DBX to open it again."));
        }
        let Some(proc) = self.proc.as_mut() else { return };
        if proc.exited() {
            let early = self.win.is_none() && !self.started.is_some_and(|t| t.elapsed() > FIND_TIMEOUT);
            let (pid, exe) = (proc.id(), self.exe.clone());
            let child = matches!(proc, Proc::Child(_));
            self.clear_record();
            sys::set_active(None);
            sys::watch(None);
            set_attached(None);
            self.reset();
            match exe {
                Some(exe) if early && child => self.find_other(&exe, pid),
                _ => self.note = Some(String::from("DBX closed. Launch DBX to open it again.")),
            }
            return;
        }
        let pid = proc.id();
        if self.win.is_none() {
            let due = self.last_search.is_none_or(|t| t.elapsed() > Duration::from_millis(50));
            if !due || self.started.is_some_and(|t| t.elapsed() > FIND_TIMEOUT) {
                return;
            }
            self.last_search = Some(Instant::now());
            self.win = sys::find(pid);
        }
        let Some(win) = self.win else { return };
        if self.saved.is_some() && self.watchdog.as_ref().is_some_and(|w| w.misses() >= HUNG_AFTER) {
            self.detach_hung();
            return;
        }
        // Calls below wait for DBX's UI thread; skip them while it does not answer.
        if self.watchdog.as_ref().is_some_and(|w| w.misses() > 0) {
            return;
        }
        if !self.wants(embed) {
            self.detach();
            if std::mem::take(&mut self.reveal) {
                sys::reveal(win);
            }
            return;
        }
        if let (Some(host), Some(_)) = (self.host, self.saved) {
            if sys::escaped(host, win) {
                sys::reattach(host, win);
                self.placed = None;
                // DBX showed it while it escaped; hidden again below when another page is up.
                self.shown = sys::visible(win);
            }
        }
        let Some(r) = slot else {
            if self.saved.is_some() && self.shown {
                sys::set_active(None);
                sys::show(win, false);
                self.shown = false;
            }
            return;
        };
        if self.saved.is_none() {
            if self.host.is_none() {
                self.host = sys::own_window();
            }
            let Some(host) = self.host else { return };
            // A fresh DBX shows its window itself once its page is ready; an adopted one that
            // hides in its tray is shown right away.
            let fresh = matches!(self.proc, Some(Proc::Child(_)));
            self.pending = fresh && !sys::visible(win) && self.started.is_some_and(|t| t.elapsed() < FIND_TIMEOUT);
            self.saved = sys::attach(host, win);
            self.placed = None;
            self.shown = false;
            if let Some(saved) = self.saved {
                guard_panics();
                set_attached(Some((host, win, saved)));
                sys::watch(Some((pid, win)));
                self.watchdog = Some(Watchdog::start(win));
                self.write_record();
            }
        }
        let Some(host) = self.host else { return };
        let cut = holes.to_vec();
        if self.placed.as_ref().is_none_or(|(at, h)| *at != r || *h != cut) || sys::drifted(host, win, r) {
            sys::place(host, win, r, &cut);
            self.placed = Some((r, cut));
        }
        if self.pending {
            if !sys::visible(win) && self.started.is_some_and(|t| t.elapsed() < FIND_TIMEOUT) {
                return;
            }
            self.pending = false;
        }
        if !self.shown {
            sys::show(win, true);
            self.shown = true;
            sys::focus(win);
        }
        sys::set_active(Some((host, win)));
    }

    /// Back to a normal, visible top-level window: DBX's own placement from before embedding
    /// (it saves that on exit), or the spot it filled when that placement is off-screen.
    pub fn detach(&mut self) {
        sys::set_active(None);
        if let (Some(host), Some(win), Some(saved)) = (self.host, self.win, self.saved.take()) {
            set_attached(None);
            sys::watch(None);
            self.watchdog = None;
            sys::detach(host, win, saved, self.slot());
            self.write_record();
        }
        self.shown = false;
        self.placed = None;
    }

    fn slot(&self) -> [i32; 4] {
        self.placed.as_ref().map_or([0, 0, 1000, 700], |(r, _)| *r)
    }

    /// DBX stopped answering. Detaching sends it messages too, so that runs on its own thread
    /// and finishes whenever DBX wakes up; glint's UI thread never waits for it.
    fn detach_hung(&mut self) {
        sys::set_active(None);
        if let (Some(host), Some(win), Some(saved)) = (self.host, self.win, self.saved.take()) {
            set_attached(None);
            sys::watch(None);
            let slot = self.slot();
            let _ = std::thread::Builder::new().name("dbx-detach".into()).spawn(move || sys::detach(host, win, saved, slot));
        }
        self.watchdog = None;
        self.detached = true;
        self.shown = false;
        self.placed = None;
        self.note = Some(String::from("DBX is not responding — detached"));
        self.write_record();
    }

    pub fn set_detached(&mut self, detached: bool) {
        self.detached = detached;
        if detached {
            self.detach();
        }
    }

    /// Asks DBX to quit (window close / SIGTERM); a DBX without a known window is killed.
    /// DBX saves its window placement while quitting, so it gets its own window back first.
    pub fn close(&mut self) {
        if self.proc.is_none() {
            return;
        }
        if self.watchdog.as_ref().is_none_or(|w| w.misses() == 0) {
            self.detach();
            self.detached = true;
        }
        let Some(proc) = self.proc.as_mut() else { return };
        if !sys::close(self.win, proc.id()) {
            match proc {
                Proc::Child(child) => {
                    let _ = child.kill();
                }
                Proc::Adopted(pid) => {
                    let pid = *pid;
                    if self.exe.as_deref().is_some_and(|exe| runs(pid, exe)) {
                        sys::terminate(pid);
                    }
                }
            }
        }
    }

    /// Hard stop for "Relaunch": DBX may be hung.
    pub fn kill(&mut self) {
        sys::set_active(None);
        sys::watch(None);
        set_attached(None);
        match self.proc.take() {
            Some(Proc::Child(mut child)) => {
                let _ = child.kill();
                let _ = child.wait();
            }
            Some(Proc::Adopted(pid)) => {
                if self.exe.as_deref().is_some_and(|exe| runs(pid, exe)) {
                    sys::terminate(pid);
                }
            }
            None => {}
        }
        self.clear_record();
        self.reset();
    }

    /// glint is exiting: never leave DBX as an invisible child of a destroyed window.
    pub fn shutdown(&mut self, close: bool) {
        if self.watchdog.as_ref().is_some_and(|w| w.misses() > 0) {
            // A hung DBX would hang glint's exit too; the panic-hook path is not needed here.
            self.detach_hung();
        } else {
            self.detach();
        }
        if close {
            self.close();
        }
    }
}

/// The embedded window, for the panic hook: a panic aborts glint (release `panic = "abort"`)
/// and destroying glint's window would take DBX's window with it.
static ATTACHED: Mutex<Option<(sys::Win, sys::Win, sys::Saved)>> = Mutex::new(None);

fn set_attached(value: Option<(sys::Win, sys::Win, sys::Saved)>) {
    if let Ok(mut slot) = ATTACHED.lock() {
        *slot = value;
    }
}

fn guard_panics() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if let Some((host, win, saved)) = ATTACHED.try_lock().ok().and_then(|mut slot| slot.take()) {
                sys::detach(host, win, saved, [0, 0, 1000, 700]);
            }
            previous(info);
        }));
    });
}

#[cfg(windows)]
mod sys {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
    use std::sync::Once;

    pub type Win = isize;

    /// Style, extended style and screen rect (l, t, r, b) of DBX's window before embedding.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Saved {
        style: isize,
        ex: isize,
        rect: [i32; 4],
    }

    #[repr(C)]
    #[derive(Default, PartialEq, Eq)]
    pub(super) struct Rect {
        pub(super) l: i32,
        pub(super) t: i32,
        r: i32,
        b: i32,
    }

    #[repr(C)]
    struct WndClass {
        style: u32,
        proc_: extern "system" fn(isize, u32, usize, isize) -> isize,
        cls_extra: i32,
        wnd_extra: i32,
        instance: isize,
        icon: isize,
        cursor: isize,
        background: isize,
        menu: *const u16,
        name: *const u16,
    }

    #[repr(C)]
    struct ProcessEntry {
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

    type EventProc = extern "system" fn(isize, u32, isize, i32, i32, u32, u32);

    #[link(name = "user32")]
    extern "system" {
        fn EnumWindows(cb: extern "system" fn(isize, isize) -> i32, lp: isize) -> i32;
        fn GetWindowThreadProcessId(h: isize, pid: *mut u32) -> u32;
        fn IsWindowVisible(h: isize) -> i32;
        fn IsWindow(h: isize) -> i32;
        fn GetWindow(h: isize, cmd: u32) -> isize;
        fn GetWindowRect(h: isize, r: *mut Rect) -> i32;
        #[cfg_attr(target_pointer_width = "32", link_name = "GetWindowLongW")]
        fn GetWindowLongPtrW(h: isize, index: i32) -> isize;
        #[cfg_attr(target_pointer_width = "32", link_name = "SetWindowLongW")]
        fn SetWindowLongPtrW(h: isize, index: i32, value: isize) -> isize;
        fn SetParent(h: isize, parent: isize) -> isize;
        fn GetParent(h: isize) -> isize;
        fn SetWindowPos(h: isize, after: isize, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
        fn ShowWindow(h: isize, cmd: i32) -> i32;
        fn IsIconic(h: isize) -> i32;
        fn IsZoomed(h: isize) -> i32;
        fn PostMessageW(h: isize, msg: u32, w: usize, l: isize) -> i32;
        fn SendMessageTimeoutW(h: isize, msg: u32, w: usize, l: isize, flags: u32, ms: u32, result: *mut usize) -> isize;
        fn MapWindowPoints(from: isize, to: isize, points: *mut Rect, count: u32) -> i32;
        fn SetForegroundWindow(h: isize) -> i32;
        fn GetForegroundWindow() -> isize;
        fn GetClientRect(h: isize, r: *mut Rect) -> i32;
        fn SetWindowRgn(h: isize, rgn: isize, redraw: i32) -> i32;
        fn GetDpiForWindow(h: isize) -> u32;
        fn MonitorFromRect(r: *const Rect, flags: u32) -> isize;
        fn RegisterClassW(class: *const WndClass) -> u16;
        fn CreateWindowExW(ex: u32, class: *const u16, name: *const u16, style: u32, x: i32, y: i32, w: i32, h: i32, parent: isize, menu: isize, instance: isize, param: *mut core::ffi::c_void) -> isize;
        fn DefWindowProcW(h: isize, msg: u32, w: usize, l: isize) -> isize;
        fn RegisterHotKey(h: isize, id: i32, mods: u32, vk: u32) -> i32;
        fn UnregisterHotKey(h: isize, id: i32) -> i32;
        fn SetWinEventHook(min: u32, max: u32, module: isize, cb: EventProc, pid: u32, tid: u32, flags: u32) -> isize;
        fn UnhookWinEvent(hook: isize) -> i32;
    }

    #[link(name = "gdi32")]
    extern "system" {
        fn CreateRectRgn(l: i32, t: i32, r: i32, b: i32) -> isize;
        fn CombineRgn(dst: isize, a: isize, b: isize, mode: i32) -> i32;
        fn DeleteObject(h: isize) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(name: *const u16) -> isize;
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> isize;
        fn CloseHandle(h: isize) -> i32;
        fn GetExitCodeProcess(h: isize, code: *mut u32) -> i32;
        fn QueryFullProcessImageNameW(h: isize, flags: u32, buf: *mut u16, len: *mut u32) -> i32;
        fn TerminateProcess(h: isize, code: u32) -> i32;
        fn WaitForSingleObject(h: isize, ms: u32) -> u32;
        fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> isize;
        fn Process32FirstW(snap: isize, entry: *mut ProcessEntry) -> i32;
        fn Process32NextW(snap: isize, entry: *mut ProcessEntry) -> i32;
    }

    const GWL_STYLE: i32 = -16;
    const GWL_EXSTYLE: i32 = -20;
    const WS_CHILD: u32 = 0x4000_0000;
    const WS_VISIBLE: u32 = 0x1000_0000;
    const WS_MINIMIZE: u32 = 0x2000_0000;
    const WS_MAXIMIZE: u32 = 0x0100_0000;
    const WS_THICKFRAME: u32 = 0x0004_0000;
    const WS_OVERLAPPEDWINDOW: u32 = 0x00CF_0000;
    const WS_CLIPCHILDREN: u32 = 0x0200_0000;
    const WS_FRAME: u32 = 0x8000_0000 // WS_POPUP
        | WS_MINIMIZE
        | WS_MAXIMIZE
        | 0x00C0_0000 // WS_CAPTION
        | 0x0008_0000 // WS_SYSMENU
        | WS_THICKFRAME
        | 0x0003_0000; // WS_MINIMIZEBOX | WS_MAXIMIZEBOX
    const WS_EX_FRAME: u32 = 0x0004_0000 // WS_EX_APPWINDOW
        | 0x0002_0000 // WS_EX_STATICEDGE
        | 0x0000_0200 // WS_EX_CLIENTEDGE
        | 0x0000_0100 // WS_EX_WINDOWEDGE
        | 0x0000_0001; // WS_EX_DLGMODALFRAME
    const SWP_NOSIZE: u32 = 0x1;
    const SWP_NOMOVE: u32 = 0x2;
    const SWP_NOZORDER: u32 = 0x4;
    const SWP_NOACTIVATE: u32 = 0x10;
    const SWP_FRAMECHANGED: u32 = 0x20;
    const SWP_SHOWWINDOW: u32 = 0x40;
    const SW_HIDE: i32 = 0;
    const SW_SHOWNOACTIVATE: i32 = 4;
    const SW_SHOW: i32 = 5;
    const SW_SHOWNA: i32 = 8;
    const WM_CLOSE: u32 = 0x0010;
    const WM_CANCELMODE: u32 = 0x001F;
    const WM_HOTKEY: u32 = 0x0312;
    const EVENT_SYSTEM_FOREGROUND: u32 = 0x0003;
    const EVENT_SYSTEM_MOVESIZESTART: u32 = 0x000A;
    const EVENT_OBJECT_LOCATIONCHANGE: u32 = 0x800B;
    const MOD_CONTROL: u32 = 0x0002;
    const MOD_NOREPEAT: u32 = 0x4000;
    const STILL_ACTIVE: u32 = 259;
    const PROCESS_TERMINATE: u32 = 0x0001;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const SYNCHRONIZE: u32 = 0x0010_0000;

    pub fn supported() -> Result<(), &'static str> {
        Ok(())
    }

    struct Search {
        pid: u32,
        best: isize,
        area: i64,
    }

    extern "system" fn visit(h: isize, lp: isize) -> i32 {
        // SAFETY: `lp` is the `&mut Search` passed by `find` for the duration of EnumWindows.
        let search = unsafe { &mut *(lp as *mut Search) };
        let mut pid = 0;
        let mut r = Rect::default();
        unsafe {
            GetWindowThreadProcessId(h, &mut pid);
            if pid != search.pid || GetWindow(h, 4 /* GW_OWNER */) != 0 {
                return 1;
            }
            // DBX creates its main window hidden and shows it about a second later; taking it
            // while hidden means it never flashes on the desktop. Hidden helper windows (tray)
            // have no sizing frame.
            if IsWindowVisible(h) == 0 && GetWindowLongPtrW(h, GWL_STYLE) as u32 & WS_THICKFRAME == 0 {
                return 1;
            }
            GetWindowRect(h, &mut r);
        }
        // Tauri keeps visible helper windows (single-instance, event target) at 0x0 or 16x16.
        let (width, height) = (r.r - r.l, r.b - r.t);
        let area = i64::from(width) * i64::from(height);
        if width >= 200 && height >= 150 && area > search.area {
            search.best = h;
            search.area = area;
        }
        1
    }

    /// The largest unowned top-level window of `pid`: visible, or hidden with a sizing frame.
    pub fn find(pid: u32) -> Option<Win> {
        let mut search = Search { pid, best: 0, area: 0 };
        unsafe { EnumWindows(visit, &mut search as *mut Search as isize) };
        (search.best != 0).then_some(search.best)
    }

    pub fn own_window() -> Option<Win> {
        find(std::process::id())
    }

    pub fn encode(s: Saved) -> String {
        let [l, t, r, b] = s.rect;
        format!("{} {} {l} {t} {r} {b}", s.style, s.ex)
    }

    pub fn decode(text: &str) -> Option<Saved> {
        let n: Vec<i64> = text.split_whitespace().map(|v| v.parse().ok()).collect::<Option<_>>()?;
        let [style, ex, l, t, r, b] = n[..] else { return None };
        let i = |v: i64| i32::try_from(v).ok();
        Some(Saved { style: style as isize, ex: ex as isize, rect: [i(l)?, i(t)?, i(r)?, i(b)?] })
    }

    pub fn attach(host: Win, win: Win) -> Option<Saved> {
        unsafe {
            if IsIconic(win) != 0 || IsZoomed(win) != 0 {
                ShowWindow(win, SW_SHOWNOACTIVATE);
            }
            let mut r = Rect::default();
            GetWindowRect(win, &mut r);
            let saved = Saved { style: GetWindowLongPtrW(win, GWL_STYLE), ex: GetWindowLongPtrW(win, GWL_EXSTYLE), rect: [r.l, r.t, r.r, r.b] };
            // glow paints the whole client area; clipping keeps it off DBX.
            let host_style = GetWindowLongPtrW(host, GWL_STYLE) as u32;
            SetWindowLongPtrW(host, GWL_STYLE, (host_style | WS_CLIPCHILDREN) as i32 as isize);
            reattach(host, win);
            Some(saved)
        }
    }

    /// Makes `win` a frameless child of `host` (again).
    pub fn reattach(host: Win, win: Win) {
        unsafe {
            let style = GetWindowLongPtrW(win, GWL_STYLE) as u32;
            let ex = GetWindowLongPtrW(win, GWL_EXSTYLE) as u32;
            SetWindowLongPtrW(win, GWL_STYLE, ((style & !WS_FRAME) | WS_CHILD) as i32 as isize);
            SetWindowLongPtrW(win, GWL_EXSTYLE, (ex & !WS_EX_FRAME) as i32 as isize);
            SetParent(win, host);
            SetWindowPos(win, 0, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
        }
    }

    /// tao rewrites its window style when DBX shows its window (DBX does that about a second
    /// after start, after glint already took the hidden window), dropping `WS_CHILD`.
    pub fn escaped(host: Win, win: Win) -> bool {
        unsafe { GetWindowLongPtrW(win, GWL_STYLE) as u32 & WS_CHILD == 0 || GetParent(win) != host }
    }

    /// DBX's client rect and window rect, both in `host` client coordinates.
    pub(super) fn rects(host: Win, win: Win) -> (Rect, Rect) {
        let (mut client, mut outer) = (Rect::default(), Rect::default());
        unsafe {
            GetClientRect(win, &mut client);
            MapWindowPoints(win, host, &mut client, 2);
            GetWindowRect(win, &mut outer);
            MapWindowPoints(0, host, &mut outer, 2);
        }
        (client, outer)
    }

    /// Puts DBX's client area exactly on the slot. tao keeps its invisible resize borders as
    /// non-client area even without a frame, so those go outside the slot and get clipped off.
    /// `holes` (glint toasts, tooltips, popups over the slot) are cut out of DBX's region so
    /// glint's own drawing shows through; a child window always covers its parent otherwise.
    pub fn place(host: Win, win: Win, [x, y, w, h]: [i32; 4], holes: &[[i32; 4]]) {
        unsafe {
            // DBX's own minimize/maximize buttons act on the child window; undo them.
            if IsIconic(win) != 0 || IsZoomed(win) != 0 {
                ShowWindow(win, SW_SHOWNOACTIVATE);
            }
        }
        let (c, o) = rects(host, win);
        let (l, t, r, b) = (c.l - o.l, c.t - o.t, o.r - c.r, o.b - c.b);
        unsafe {
            SetWindowPos(win, 0, x - l, y - t, w + l + r, h + t + b, SWP_NOZORDER | SWP_NOACTIVATE);
            let region = CreateRectRgn(l, t, l + w, t + h);
            // DBX draws its own minimize/maximize/close (three 46 x 40 px buttons, flush with its
            // top-right corner); inside glint they only fight the page, so they are cut off.
            let scale = GetDpiForWindow(win).max(96) as f32 / 96.0;
            let (cw, ch) = ((138.0 * scale).round() as i32, (40.0 * scale).round() as i32);
            let controls = CreateRectRgn(l + w - cw, t, l + w, t + ch);
            CombineRgn(region, region, controls, 4 /* RGN_DIFF */);
            DeleteObject(controls);
            for &[hx, hy, hw, hh] in holes {
                let (hx, hy) = (hx - x + l, hy - y + t);
                let hole = CreateRectRgn(hx, hy, hx + hw, hy + hh);
                CombineRgn(region, region, hole, 4 /* RGN_DIFF */);
                DeleteObject(hole);
            }
            // The system owns the region from here on.
            if SetWindowRgn(win, region, 1) == 0 {
                DeleteObject(region);
            }
        }
    }

    /// DBX moved or resized itself (e.g. its own maximize button).
    pub fn drifted(host: Win, win: Win, [x, y, w, h]: [i32; 4]) -> bool {
        let resized = unsafe { IsIconic(win) != 0 || IsZoomed(win) != 0 };
        resized || rects(host, win).0 != Rect { l: x, t: y, r: x + w, b: y + h }
    }

    pub fn show(win: Win, on: bool) {
        unsafe { ShowWindow(win, if on { SW_SHOWNA } else { SW_HIDE }) };
    }

    pub fn visible(win: Win) -> bool {
        unsafe { IsWindowVisible(win) != 0 }
    }

    pub fn focus(_win: Win) {}

    /// Shows an adopted top-level window that DBX had hidden (minimized to its tray).
    pub fn reveal(win: Win) {
        unsafe {
            if GetWindowLongPtrW(win, GWL_STYLE) as u32 & WS_CHILD == 0 {
                ShowWindow(win, SW_SHOW);
            }
        }
    }

    /// Back to a top-level window at its pre-embed rect, or over `fallback` (host client
    /// coordinates) when that rect is no longer on a monitor. DBX saves this placement on exit.
    pub fn detach(host: Win, win: Win, saved: Saved, [x, y, w, h]: [i32; 4]) {
        let [l, t, r, b] = saved.rect;
        let mut rect = Rect { l, t, r, b };
        unsafe {
            if r - l < 200 || b - t < 150 || MonitorFromRect(&rect, 0 /* MONITOR_DEFAULTTONULL */) == 0 {
                rect = Rect { l: x, t: y, r: x + w, b: y + h };
                MapWindowPoints(host, 0, &mut rect, 2);
            }
            SetWindowRgn(win, 0, 1);
            SetParent(win, 0);
            let style = (saved.style as u32 & !(WS_CHILD | WS_MINIMIZE | WS_MAXIMIZE)) | WS_VISIBLE;
            SetWindowLongPtrW(win, GWL_STYLE, style as i32 as isize);
            SetWindowLongPtrW(win, GWL_EXSTYLE, saved.ex);
            SetWindowPos(win, 0, rect.l, rect.t, rect.r - rect.l, rect.b - rect.t, SWP_NOZORDER | SWP_FRAMECHANGED | SWP_SHOWWINDOW);
            SetForegroundWindow(win);
        }
    }

    /// Recovery: a window still styled as a child (glint died mid-detach) gets its frame back.
    pub fn restore(win: Win, saved: Option<Saved>) {
        unsafe {
            let style = GetWindowLongPtrW(win, GWL_STYLE);
            if style as u32 & WS_CHILD == 0 {
                return;
            }
            let saved = saved.unwrap_or(Saved {
                style: (style as u32 | WS_OVERLAPPEDWINDOW) as i32 as isize,
                ex: GetWindowLongPtrW(win, GWL_EXSTYLE),
                rect: [100, 100, 1300, 900],
            });
            detach(0, win, saved, [100, 100, 1200, 800]);
        }
    }

    pub fn close(win: Option<Win>, _pid: u32) -> bool {
        win.is_some_and(|w| unsafe { PostMessageW(w, WM_CLOSE, 0, 0) } != 0)
    }

    /// `WM_NULL` round trip; a gone window counts as answering (its exit is handled elsewhere).
    pub fn responds(win: Win, ms: u32) -> bool {
        let mut result = 0;
        unsafe { IsWindow(win) == 0 || SendMessageTimeoutW(win, 0, 0, 0, 0x2 /* SMTO_ABORTIFHUNG */, ms, &mut result) != 0 }
    }

    struct Handle(isize);

    impl Drop for Handle {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }

    fn open(pid: u32, access: u32) -> Option<Handle> {
        let h = unsafe { OpenProcess(access, 0, pid) };
        (h != 0).then_some(Handle(h))
    }

    pub fn alive(pid: u32) -> bool {
        let Some(h) = open(pid, PROCESS_QUERY_LIMITED_INFORMATION) else { return false };
        let mut code = 0;
        unsafe { GetExitCodeProcess(h.0, &mut code) != 0 && code == STILL_ACTIVE }
    }

    pub fn exe_of(pid: u32) -> Option<PathBuf> {
        let h = open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
        let mut buf = vec![0u16; 32768];
        let mut len = buf.len() as u32;
        if unsafe { QueryFullProcessImageNameW(h.0, 0, buf.as_mut_ptr(), &mut len) } == 0 {
            return None;
        }
        Some(PathBuf::from(OsString::from_wide(&buf[..len as usize])))
    }

    /// Stops `pid` and waits up to 3 s for it to be gone.
    pub fn terminate(pid: u32) -> bool {
        let Some(h) = open(pid, PROCESS_TERMINATE | SYNCHRONIZE) else { return !alive(pid) };
        unsafe { TerminateProcess(h.0, 1) != 0 && WaitForSingleObject(h.0, 3000) == 0 }
    }

    /// (pid, parent pid) of every process.
    pub fn processes() -> Vec<(u32, u32)> {
        let mut out = Vec::new();
        unsafe {
            let snap = CreateToolhelp32Snapshot(0x2 /* TH32CS_SNAPPROCESS */, 0);
            if snap == -1 {
                return out;
            }
            let snap = Handle(snap);
            let mut entry: ProcessEntry = std::mem::zeroed();
            entry.size = std::mem::size_of::<ProcessEntry>() as u32;
            let mut ok = Process32FirstW(snap.0, &mut entry);
            while ok != 0 {
                out.push((entry.pid, entry.ppid));
                ok = Process32NextW(snap.0, &mut entry);
            }
        }
        out
    }

    // --- glint shortcuts while DBX has the keyboard, and DBX moving itself -----------------
    //
    // Keys typed into DBX go to DBX's thread, so glint's Ctrl+B / Ctrl+Q never see them.
    // `RegisterHotKey` takes those two (and only those) while glint's window is the
    // foreground window and DBX is shown in it; a foreground WinEvent unregisters them the
    // moment another app comes forward, so other apps keep their Ctrl+B / Ctrl+Q.
    // Ctrl+S stays with DBX (its own save).

    /// The embedded DBX window while it is shown on the Database page, and glint's window.
    static ACTIVE: AtomicIsize = AtomicIsize::new(0);
    static HOST: AtomicIsize = AtomicIsize::new(0);
    /// The embedded DBX window (shown or not) whose own moves are undone at once.
    static EMBEDDED: AtomicIsize = AtomicIsize::new(0);
    static DBX_HOOK: AtomicIsize = AtomicIsize::new(0);
    static KEYS_WIN: AtomicIsize = AtomicIsize::new(0);
    static REGISTERED: AtomicBool = AtomicBool::new(false);
    static HITS: AtomicU32 = AtomicU32::new(0);
    const KEY_SIDEBAR: i32 = 1;
    const KEY_QUIT: i32 = 2;

    extern "system" fn keys_proc(h: isize, msg: u32, w: usize, l: isize) -> isize {
        if msg == WM_HOTKEY {
            HITS.fetch_or(1 << (w & 31), Ordering::Relaxed);
            super::wake();
            return 0;
        }
        unsafe { DefWindowProcW(h, msg, w, l) }
    }

    /// Out-of-context WinEvents arrive on glint's UI thread while it waits for messages.
    extern "system" fn on_event(_hook: isize, event: u32, h: isize, object: i32, _child: i32, _thread: u32, _time: u32) {
        if event == EVENT_SYSTEM_FOREGROUND {
            sync_hotkeys();
            return;
        }
        if h == 0 || object != 0 /* OBJID_WINDOW */ || h != EMBEDDED.load(Ordering::Relaxed) {
            return;
        }
        match event {
            // DBX's title bar lives in its web view and starts a system move loop on drag,
            // which would move it around inside glint. Cancel the loop before it moves.
            EVENT_SYSTEM_MOVESIZESTART => {
                unsafe { PostMessageW(h, WM_CANCELMODE, 0, 0) };
                super::wake();
            }
            // Shown, restyled, minimized, maximized or moved by DBX itself: the next frame puts
            // it back (`escaped`, `drifted`).
            _ => super::wake(),
        }
    }

    fn install() {
        static ONCE: Once = Once::new();
        ONCE.call_once(|| unsafe {
            let name: Vec<u16> = "glint-dbx-keys\0".encode_utf16().collect();
            let instance = GetModuleHandleW(std::ptr::null());
            let class = WndClass {
                style: 0,
                proc_: keys_proc,
                cls_extra: 0,
                wnd_extra: 0,
                instance,
                icon: 0,
                cursor: 0,
                background: 0,
                menu: std::ptr::null(),
                name: name.as_ptr(),
            };
            RegisterClassW(&class);
            // A message-only window (HWND_MESSAGE) on glint's UI thread; winit's loop dispatches to it.
            let keys = CreateWindowExW(0, name.as_ptr(), std::ptr::null(), 0, 0, 0, 0, 0, -3, 0, instance, std::ptr::null_mut());
            KEYS_WIN.store(keys, Ordering::Relaxed);
            SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, 0, on_event, 0, 0, 0 /* WINEVENT_OUTOFCONTEXT */);
        });
    }

    fn sync_hotkeys() {
        let keys = KEYS_WIN.load(Ordering::Relaxed);
        if keys == 0 {
            return;
        }
        let host = HOST.load(Ordering::Relaxed);
        let want = ACTIVE.load(Ordering::Relaxed) != 0 && host != 0 && unsafe { GetForegroundWindow() } == host;
        if REGISTERED.swap(want, Ordering::Relaxed) == want {
            return;
        }
        unsafe {
            if want {
                RegisterHotKey(keys, KEY_SIDEBAR, MOD_CONTROL | MOD_NOREPEAT, u32::from(b'B'));
                RegisterHotKey(keys, KEY_QUIT, MOD_CONTROL | MOD_NOREPEAT, u32::from(b'Q'));
            } else {
                UnregisterHotKey(keys, KEY_SIDEBAR);
                UnregisterHotKey(keys, KEY_QUIT);
            }
        }
    }

    /// (host, DBX) while DBX is embedded and shown; `None` otherwise. UI thread only.
    pub fn set_active(active: Option<(Win, Win)>) {
        let (host, win) = active.unwrap_or((0, 0));
        if win != 0 {
            install();
        }
        HOST.store(host, Ordering::Relaxed);
        ACTIVE.store(win, Ordering::Relaxed);
        sync_hotkeys();
    }

    /// Watches DBX's own window events while it is embedded. UI thread only.
    pub fn watch(target: Option<(u32, Win)>) {
        let old = DBX_HOOK.swap(0, Ordering::Relaxed);
        if old != 0 {
            unsafe { UnhookWinEvent(old) };
        }
        EMBEDDED.store(target.map_or(0, |(_, win)| win), Ordering::Relaxed);
        if let Some((pid, _)) = target {
            let hook = unsafe { SetWinEventHook(EVENT_SYSTEM_MOVESIZESTART, EVENT_OBJECT_LOCATIONCHANGE, 0, on_event, pid, 0, 0) };
            DBX_HOOK.store(hook, Ordering::Relaxed);
        }
    }

    pub fn take_hotkeys() -> (bool, bool) {
        let hits = HITS.swap(0, Ordering::Relaxed);
        (hits & (1 << KEY_SIDEBAR) != 0, hits & (1 << KEY_QUIT) != 0)
    }
}

/// Xlib is loaded with `dlopen`, like winit does, so building glint never needs libX11 headers.
#[cfg(target_os = "linux")]
mod sys {
    use std::ffi::{c_char, c_int, c_long, c_uchar, c_uint, c_ulong, c_void};
    use std::path::PathBuf;
    use std::sync::OnceLock;
    use std::time::{Duration, Instant};

    pub type Win = c_ulong;
    pub type Saved = ();
    type Dpy = *mut c_void;

    extern "C" {
        fn dlopen(name: *const c_char, flags: c_int) -> *mut c_void;
        fn dlsym(lib: *mut c_void, name: *const c_char) -> *mut c_void;
        fn kill(pid: c_int, sig: c_int) -> c_int;
    }

    macro_rules! xlib {
        ($($name:ident: fn($($arg:ty),*) -> $ret:ty;)*) => {
            #[allow(non_snake_case)]
            struct Xlib { $($name: unsafe extern "C" fn($($arg),*) -> $ret,)* }

            fn load() -> Option<Xlib> {
                unsafe {
                    let lib = dlopen(c"libX11.so.6".as_ptr(), 1 /* RTLD_LAZY */);
                    if lib.is_null() {
                        return None;
                    }
                    Some(Xlib {$($name: {
                        let f = dlsym(lib, concat!(stringify!($name), "\0").as_ptr().cast());
                        if f.is_null() {
                            return None;
                        }
                        std::mem::transmute::<*mut c_void, unsafe extern "C" fn($($arg),*) -> $ret>(f)
                    },)*})
                }
            }
        };
    }

    xlib! {
        XOpenDisplay: fn(*const c_char) -> Dpy;
        XCloseDisplay: fn(Dpy) -> c_int;
        XDefaultRootWindow: fn(Dpy) -> Win;
        XInternAtom: fn(Dpy, *const c_char, c_int) -> c_ulong;
        XQueryTree: fn(Dpy, Win, *mut Win, *mut Win, *mut *mut Win, *mut c_uint) -> c_int;
        XFree: fn(*mut c_void) -> c_int;
        XGetWindowProperty: fn(Dpy, Win, c_ulong, c_long, c_long, c_int, c_ulong, *mut c_ulong, *mut c_int, *mut c_ulong, *mut c_ulong, *mut *mut c_uchar) -> c_int;
        XGetGeometry: fn(Dpy, Win, *mut Win, *mut c_int, *mut c_int, *mut c_uint, *mut c_uint, *mut c_uint, *mut c_uint) -> c_int;
        XTranslateCoordinates: fn(Dpy, Win, Win, c_int, c_int, *mut c_int, *mut c_int, *mut Win) -> c_int;
        XReparentWindow: fn(Dpy, Win, Win, c_int, c_int) -> c_int;
        XMoveResizeWindow: fn(Dpy, Win, c_int, c_int, c_uint, c_uint) -> c_int;
        XMapWindow: fn(Dpy, Win) -> c_int;
        XUnmapWindow: fn(Dpy, Win) -> c_int;
        XSetInputFocus: fn(Dpy, Win, c_int, c_ulong) -> c_int;
        XSync: fn(Dpy, c_int) -> c_int;
    }

    fn xlib() -> Option<&'static Xlib> {
        static LIB: OnceLock<Option<Xlib>> = OnceLock::new();
        LIB.get_or_init(load).as_ref()
    }

    /// One short-lived connection per call; calls are rare (attach, resize, page switch).
    struct Conn {
        x: &'static Xlib,
        dpy: Dpy,
    }

    impl Drop for Conn {
        fn drop(&mut self) {
            unsafe {
                (self.x.XSync)(self.dpy, 0);
                (self.x.XCloseDisplay)(self.dpy);
            }
        }
    }

    fn conn() -> Option<Conn> {
        let x = xlib()?;
        let dpy = unsafe { (x.XOpenDisplay)(std::ptr::null()) };
        (!dpy.is_null()).then_some(Conn { x, dpy })
    }

    pub fn supported() -> Result<(), &'static str> {
        if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) {
            return Err("Wayland does not let glint host another app's window");
        }
        if std::env::var_os("DISPLAY").is_none_or(|v| v.is_empty()) || xlib().is_none() {
            return Err("No X11 display (libX11) is available");
        }
        Ok(())
    }

    /// Is `pid` the process `root` or one of its descendants (AppImage runtimes fork)?
    fn descends(mut pid: u32, root: u32) -> bool {
        for _ in 0..32 {
            if pid == root {
                return true;
            }
            let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else { return false };
            let Some(ppid) = stat.rsplit_once(')').and_then(|(_, rest)| rest.split_whitespace().nth(1)?.parse().ok()) else {
                return false;
            };
            if ppid <= 1 {
                return false;
            }
            pid = ppid;
        }
        false
    }

    impl Conn {
        fn prop(&self, w: Win, atom: c_ulong) -> Option<c_ulong> {
            let (mut kind, mut format, mut n, mut after) = (0, 0, 0, 0);
            let mut data: *mut c_uchar = std::ptr::null_mut();
            unsafe {
                let ok = (self.x.XGetWindowProperty)(
                    self.dpy, w, atom, 0, 1, 0, 0 /* AnyPropertyType */, &mut kind, &mut format, &mut n, &mut after, &mut data,
                ) == 0;
                let value = (ok && !data.is_null() && n > 0 && format == 32).then(|| *(data as *const c_ulong));
                if !data.is_null() {
                    (self.x.XFree)(data.cast());
                }
                value
            }
        }

        fn area(&self, w: Win) -> u64 {
            let (mut root, mut x, mut y, mut width, mut height, mut border, mut depth) = (0, 0, 0, 0, 0, 0, 0);
            unsafe { (self.x.XGetGeometry)(self.dpy, w, &mut root, &mut x, &mut y, &mut width, &mut height, &mut border, &mut depth) };
            // Skip tiny helper windows, as on Windows.
            if width < 200 || height < 150 {
                return 0;
            }
            u64::from(width) * u64::from(height)
        }

        /// Managed client windows (`WM_STATE` set) whose `_NET_WM_PID` belongs to `pid`.
        fn visit(&self, w: Win, depth: u32, pid: u32, atoms: (c_ulong, c_ulong), best: &mut (Win, u64)) {
            if self.prop(w, atoms.1).is_some() {
                if self.prop(w, atoms.0).is_some_and(|p| descends(p as u32, pid)) {
                    let area = self.area(w);
                    if area > best.1 {
                        *best = (w, area);
                    }
                }
                return;
            }
            if depth == 0 {
                return;
            }
            let (mut root, mut parent, mut kids, mut n) = (0, 0, std::ptr::null_mut(), 0);
            unsafe {
                if (self.x.XQueryTree)(self.dpy, w, &mut root, &mut parent, &mut kids, &mut n) == 0 || kids.is_null() {
                    return;
                }
                for &kid in std::slice::from_raw_parts(kids, n as usize) {
                    self.visit(kid, depth - 1, pid, atoms, best);
                }
                (self.x.XFree)(kids.cast());
            }
        }
    }

    pub fn find(pid: u32) -> Option<Win> {
        let c = conn()?;
        let atoms = unsafe {
            ((c.x.XInternAtom)(c.dpy, c"_NET_WM_PID".as_ptr(), 1), (c.x.XInternAtom)(c.dpy, c"WM_STATE".as_ptr(), 1))
        };
        if atoms.0 == 0 || atoms.1 == 0 {
            return None;
        }
        let root = unsafe { (c.x.XDefaultRootWindow)(c.dpy) };
        let mut best = (0, 0);
        c.visit(root, 3, pid, atoms, &mut best);
        (best.0 != 0).then_some(best.0)
    }

    pub fn own_window() -> Option<Win> {
        find(std::process::id())
    }

    pub fn encode(_saved: Saved) -> String {
        String::new()
    }

    pub fn decode(_text: &str) -> Option<Saved> {
        None
    }

    pub fn attach(host: Win, win: Win) -> Option<Saved> {
        let c = conn()?;
        unsafe {
            // The window manager drops its frame when the client leaves the root window.
            (c.x.XReparentWindow)(c.dpy, win, host, 0, 0);
            (c.x.XMapWindow)(c.dpy, win);
        }
        Some(())
    }

    /// X11 has no cheap per-window clip here; toasts move off DBX's area instead (`cuts_holes`).
    pub fn place(_host: Win, win: Win, [x, y, w, h]: [i32; 4], _holes: &[[i32; 4]]) {
        if let Some(c) = conn() {
            unsafe { (c.x.XMoveResizeWindow)(c.dpy, win, x, y, w.max(1) as c_uint, h.max(1) as c_uint) };
        }
    }

    pub fn drifted(_host: Win, _win: Win, _r: [i32; 4]) -> bool {
        false
    }

    pub fn escaped(_host: Win, _win: Win) -> bool {
        false
    }

    pub fn reattach(_host: Win, _win: Win) {}

    /// `find` only returns mapped (managed) windows on X11.
    pub fn visible(_win: Win) -> bool {
        true
    }

    pub fn show(win: Win, on: bool) {
        if let Some(c) = conn() {
            unsafe { if on { (c.x.XMapWindow)(c.dpy, win) } else { (c.x.XUnmapWindow)(c.dpy, win) } };
        }
    }

    /// The window manager only focuses top-level windows, so hand focus over explicitly.
    pub fn focus(win: Win) {
        if let Some(c) = conn() {
            unsafe { (c.x.XSetInputFocus)(c.dpy, win, 2 /* RevertToParent */, 0 /* CurrentTime */) };
        }
    }

    pub fn reveal(win: Win) {
        show(win, true);
    }

    pub fn detach(host: Win, win: Win, _saved: Saved, [x, y, _, _]: [i32; 4]) {
        let Some(c) = conn() else { return };
        unsafe {
            let root = (c.x.XDefaultRootWindow)(c.dpy);
            let (mut sx, mut sy, mut child) = (0, 0, 0);
            (c.x.XTranslateCoordinates)(c.dpy, host, root, x, y, &mut sx, &mut sy, &mut child);
            // Mapping a root child becomes a MapRequest, so the window manager frames it again.
            (c.x.XReparentWindow)(c.dpy, win, root, sx, sy);
            (c.x.XMapWindow)(c.dpy, win);
        }
    }

    /// A window found by `find` is a managed top-level window already.
    pub fn restore(_win: Win, _saved: Option<Saved>) {}

    pub fn close(_win: Option<Win>, pid: u32) -> bool {
        unsafe { kill(pid as c_int, 15 /* SIGTERM */) == 0 }
    }

    /// Another X client cannot stall glint's event loop, so there is nothing to watch.
    pub fn responds(_win: Win, _ms: u32) -> bool {
        true
    }

    pub fn alive(pid: u32) -> bool {
        std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .is_ok_and(|stat| stat.rsplit_once(')').is_some_and(|(_, rest)| !rest.trim_start().starts_with('Z')))
    }

    pub fn exe_of(pid: u32) -> Option<PathBuf> {
        std::fs::read_link(format!("/proc/{pid}/exe")).ok()
    }

    /// SIGTERM, then SIGKILL after 2 s; true once `pid` is gone.
    pub fn terminate(pid: u32) -> bool {
        for (sig, wait) in [(15, 2000), (9, 1000)] {
            unsafe { kill(pid as c_int, sig) };
            let start = Instant::now();
            while start.elapsed() < Duration::from_millis(wait) {
                if !alive(pid) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        !alive(pid)
    }

    /// (pid, parent pid) of every process.
    pub fn processes() -> Vec<(u32, u32)> {
        std::fs::read_dir("/proc")
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let pid: u32 = e.file_name().to_str()?.parse().ok()?;
                let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
                let ppid = stat.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse().ok()?;
                Some((pid, ppid))
            })
            .collect()
    }

    pub fn set_active(_active: Option<(Win, Win)>) {}
    pub fn watch(_target: Option<(u32, Win)>) {}
    pub fn take_hotkeys() -> (bool, bool) {
        (false, false)
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod sys {
    use std::path::PathBuf;

    pub type Win = u64;
    pub type Saved = ();

    pub fn supported() -> Result<(), &'static str> {
        Err("macOS does not let glint host another app's window")
    }
    pub fn find(_pid: u32) -> Option<Win> {
        None
    }
    pub fn own_window() -> Option<Win> {
        None
    }
    pub fn encode(_saved: Saved) -> String {
        String::new()
    }
    pub fn decode(_text: &str) -> Option<Saved> {
        None
    }
    pub fn attach(_host: Win, _win: Win) -> Option<Saved> {
        None
    }
    pub fn place(_host: Win, _win: Win, _r: [i32; 4], _holes: &[[i32; 4]]) {}
    pub fn drifted(_host: Win, _win: Win, _r: [i32; 4]) -> bool {
        false
    }
    pub fn escaped(_host: Win, _win: Win) -> bool {
        false
    }
    pub fn reattach(_host: Win, _win: Win) {}
    pub fn visible(_win: Win) -> bool {
        true
    }
    pub fn show(_win: Win, _on: bool) {}
    pub fn focus(_win: Win) {}
    pub fn reveal(_win: Win) {}
    pub fn detach(_host: Win, _win: Win, _saved: Saved, _r: [i32; 4]) {}
    pub fn restore(_win: Win, _saved: Option<Saved>) {}
    pub fn responds(_win: Win, _ms: u32) -> bool {
        true
    }
    pub fn exe_of(_pid: u32) -> Option<PathBuf> {
        None
    }
    pub fn processes() -> Vec<(u32, u32)> {
        Vec::new()
    }
    pub fn set_active(_active: Option<(Win, Win)>) {}
    pub fn watch(_target: Option<(u32, Win)>) {}
    pub fn take_hotkeys() -> (bool, bool) {
        (false, false)
    }

    #[cfg(unix)]
    extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }

    #[cfg(unix)]
    pub fn close(_win: Option<Win>, pid: u32) -> bool {
        unsafe { kill(pid as i32, 15 /* SIGTERM */) == 0 }
    }

    #[cfg(unix)]
    pub fn alive(pid: u32) -> bool {
        unsafe { kill(pid as i32, 0) == 0 }
    }

    #[cfg(unix)]
    pub fn terminate(pid: u32) -> bool {
        unsafe { kill(pid as i32, 9) == 0 }
    }

    #[cfg(not(unix))]
    pub fn close(_win: Option<Win>, _pid: u32) -> bool {
        false
    }

    #[cfg(not(unix))]
    pub fn alive(_pid: u32) -> bool {
        false
    }

    #[cfg(not(unix))]
    pub fn terminate(_pid: u32) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// DBX's own minimize/maximize/close (top right) are cut out of its region; the rest of its
    /// window, including the toolbar left of them and everything below, stays. Two hidden
    /// windows stand in for glint and DBX; nothing is shown.
    #[cfg(windows)]
    #[test]
    fn dbx_window_controls_are_cut_off() {
        #[link(name = "user32")]
        extern "system" {
            fn CreateWindowExW(ex: u32, class: *const u16, title: *const u16, style: u32, x: i32, y: i32, w: i32, h: i32, parent: isize, menu: isize, inst: isize, param: *mut core::ffi::c_void) -> isize;
            fn DestroyWindow(h: isize) -> i32;
            fn GetWindowRgn(h: isize, rgn: isize) -> i32;
            fn GetDpiForWindow(h: isize) -> u32;
        }
        #[link(name = "gdi32")]
        extern "system" {
            fn CreateRectRgn(l: i32, t: i32, r: i32, b: i32) -> isize;
            fn PtInRegion(rgn: isize, x: i32, y: i32) -> i32;
            fn DeleteObject(o: isize) -> i32;
        }
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let make = || unsafe { CreateWindowExW(0, class.as_ptr(), std::ptr::null(), 0x00CF_0000, 0, 0, 900, 700, 0, 0, 0, std::ptr::null_mut()) };
        let (host, dbx) = (make(), make());
        assert!(host != 0 && dbx != 0);
        assert!(sys::attach(host, dbx).is_some());
        let (w, h) = (800, 600);
        sys::place(host, dbx, [0, 0, w, h], &[]);
        let scale = unsafe { GetDpiForWindow(dbx) }.max(96) as f32 / 96.0;
        let (cw, ch) = ((138.0 * scale).round() as i32, (40.0 * scale).round() as i32);
        let (c, o) = sys::rects(host, dbx);
        let (l, t) = (c.l - o.l, c.t - o.t);
        let inside = unsafe {
            let rgn = CreateRectRgn(0, 0, 0, 0);
            assert!(GetWindowRgn(dbx, rgn) != 0, "a region is set");
            let at = |x: i32, y: i32| PtInRegion(rgn, l + x, t + y) != 0;
            let r = [at(w - 5, 5), at(w - cw + 2, ch - 2), at(w - cw - 3, 5), at(w - 5, ch + 3), at(w / 2, h / 2), at(5, 5)];
            DeleteObject(rgn);
            r
        };
        unsafe {
            DestroyWindow(dbx);
            DestroyWindow(host);
        }
        println!("scale {scale}: controls {cw} x {ch}; [close, min corner, left of them, below, middle, top left] = {inside:?}");
        assert_eq!(inside, [false, false, true, true, true, true]);
    }

    #[test]
    fn record_round_trips() {
        let rec = Record { pid: 4242, exe: PathBuf::from("/opt/glint/apps/dbx-1/DBX"), win: 0x3C0714, saved: String::from("1 2 3 4 5 6") };
        assert_eq!(Record::parse(&rec.to_text()), Some(rec));
    }

    #[test]
    fn record_needs_pid_and_exe() {
        assert_eq!(Record::parse("exe\t/x/DBX\n"), None);
        assert_eq!(Record::parse("pid\t12\n"), None);
        assert_eq!(Record::parse("pid\tnope\nexe\t/x/DBX\n"), None);
        let rec = Record::parse("pid\t12\r\nexe\t/x/DBX\r\nwin\tgarbage\r\n").unwrap();
        assert_eq!((rec.pid, rec.win), (12, 0));
    }

    #[test]
    fn stale_record_is_dropped() {
        let dir = std::env::temp_dir().join(format!("glint-embed-test-{}", std::process::id()));
        let path = dir.join("dbx.state");
        fs::create_dir_all(&dir).unwrap();
        // This test's own pid is alive but runs another executable: never adopted or killed.
        let rec = Record { pid: std::process::id(), exe: dir.join("DBX.exe"), ..Record::default() };
        fs::write(&path, rec.to_text()).unwrap();
        let mut dbx = Dbx::new(path.clone());
        assert_eq!(dbx.recover(), None);
        assert!(!path.exists());
        assert_eq!(dbx.state(true), State::Idle);
        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(windows)]
    #[test]
    fn saved_round_trips() {
        let saved = sys::decode("-1798569984 262144 26 26 1322 865").unwrap();
        assert_eq!(sys::decode(&sys::encode(saved)), Some(saved));
        assert_eq!(sys::decode("1 2 3"), None);
    }
}
