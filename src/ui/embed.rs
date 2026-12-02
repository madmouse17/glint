//! Hosts DBX's native window inside the Database page: `SetParent` on Windows, `XReparentWindow` on X11.
//! Wayland and macOS do not let one app host another app's window, so DBX keeps its own window there.

use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, Once};
use std::time::{Duration, Instant};

/// How long to wait for a freshly started DBX to show its window.
const FIND_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Not started from this glint session.
    Idle,
    /// Started; waiting for its window so it can be embedded.
    Starting,
    Embedded,
    /// Running in its own top-level window (detached, unsupported, or embedding off).
    OwnWindow,
}

#[derive(Default)]
pub struct Dbx {
    child: Option<Child>,
    win: Option<sys::Win>,
    host: Option<sys::Win>,
    /// Some while DBX is re-parented into glint; holds what `detach` restores.
    saved: Option<sys::Saved>,
    /// The user chose "Detach"; cleared by "Reattach" and by a new launch.
    detached: bool,
    shown: bool,
    placed: Option<[i32; 4]>,
    started: Option<Instant>,
    last_search: Option<Instant>,
    /// Why DBX is not running any more ("DBX closed").
    pub note: Option<String>,
}

/// `None` when this session can embed; else the reason DBX opens in its own window.
pub fn unsupported() -> Option<&'static str> {
    sys::supported().err()
}

impl Dbx {
    pub fn running(&self) -> bool {
        self.child.is_some()
    }

    pub fn state(&self, embed: bool) -> State {
        match (&self.child, self.saved, self.win) {
            (None, _, _) => State::Idle,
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

    fn wants(&self, embed: bool) -> bool {
        embed && !self.detached && unsupported().is_none()
    }

    pub fn launch(&mut self, mut cmd: Command) -> Result<(), String> {
        if self.child.is_some() {
            return Err(String::from("DBX is already running"));
        }
        let child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Could not launch DBX: {e}"))?;
        *self = Self { child: Some(child), host: self.host, started: Some(Instant::now()), ..Self::default() };
        Ok(())
    }

    /// Runs every frame. `slot` is the page area in physical pixels of glint's client area,
    /// `None` while another page is shown.
    pub fn tick(&mut self, slot: Option<[i32; 4]>, embed: bool) {
        let Some(child) = self.child.as_mut() else { return };
        if !matches!(child.try_wait(), Ok(None)) {
            let note = if self.win.is_some() || self.started.is_some_and(|t| t.elapsed() > FIND_TIMEOUT) {
                "DBX closed. Launch DBX to open it again."
            } else {
                "DBX exited before showing a window; another DBX may already be running"
            };
            *self = Self { host: self.host, note: Some(note.into()), ..Self::default() };
            return;
        }
        let pid = child.id();
        if self.win.is_none() {
            let due = self.last_search.is_none_or(|t| t.elapsed() > Duration::from_millis(200));
            if !due || self.started.is_some_and(|t| t.elapsed() > FIND_TIMEOUT) {
                return;
            }
            self.last_search = Some(Instant::now());
            self.win = sys::find(pid);
        }
        let Some(win) = self.win else { return };
        if !self.wants(embed) {
            self.detach();
            return;
        }
        let Some(r) = slot else {
            if self.saved.is_some() && self.shown {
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
            self.saved = sys::attach(host, win);
            self.placed = None;
            self.shown = false;
            if let Some(saved) = self.saved {
                guard_panics();
                set_attached(Some((host, win, saved)));
            }
        }
        let Some(host) = self.host else { return };
        if self.placed != Some(r) || sys::drifted(host, win, r) {
            sys::place(host, win, r);
            self.placed = Some(r);
        }
        if !self.shown {
            sys::show(win, true);
            self.shown = true;
            sys::focus(win);
        }
    }

    /// Back to a normal, visible top-level window over the spot it occupied.
    pub fn detach(&mut self) {
        if let (Some(host), Some(win), Some(saved)) = (self.host, self.win, self.saved.take()) {
            set_attached(None);
            sys::detach(host, win, saved, self.placed.unwrap_or([0, 0, 1000, 700]));
        }
        self.shown = false;
        self.placed = None;
    }

    pub fn set_detached(&mut self, detached: bool) {
        self.detached = detached;
        if detached {
            self.detach();
        }
    }

    /// Asks DBX to quit (window close / SIGTERM); a DBX without a known window is killed.
    pub fn close(&mut self) {
        let Some(child) = self.child.as_mut() else { return };
        if !sys::close(self.win, child.id()) {
            let _ = child.kill();
        }
    }

    /// Hard stop for "Relaunch": DBX may be hung.
    pub fn kill(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        *self = Self { host: self.host, ..Self::default() };
    }

    /// glint is exiting: never leave DBX as an invisible child of a destroyed window.
    pub fn shutdown(&mut self, close: bool) {
        self.detach();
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
    pub type Win = isize;
    /// Style and extended style before embedding.
    pub type Saved = (isize, isize);

    #[repr(C)]
    #[derive(Default, PartialEq, Eq)]
    struct Rect {
        l: i32,
        t: i32,
        r: i32,
        b: i32,
    }

    #[link(name = "user32")]
    extern "system" {
        fn EnumWindows(cb: extern "system" fn(isize, isize) -> i32, lp: isize) -> i32;
        fn GetWindowThreadProcessId(h: isize, pid: *mut u32) -> u32;
        fn IsWindowVisible(h: isize) -> i32;
        fn GetWindow(h: isize, cmd: u32) -> isize;
        fn GetWindowRect(h: isize, r: *mut Rect) -> i32;
        #[cfg_attr(target_pointer_width = "32", link_name = "GetWindowLongW")]
        fn GetWindowLongPtrW(h: isize, index: i32) -> isize;
        #[cfg_attr(target_pointer_width = "32", link_name = "SetWindowLongW")]
        fn SetWindowLongPtrW(h: isize, index: i32, value: isize) -> isize;
        fn SetParent(h: isize, parent: isize) -> isize;
        fn SetWindowPos(h: isize, after: isize, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
        fn ShowWindow(h: isize, cmd: i32) -> i32;
        fn IsIconic(h: isize) -> i32;
        fn IsZoomed(h: isize) -> i32;
        fn PostMessageW(h: isize, msg: u32, w: usize, l: isize) -> i32;
        fn MapWindowPoints(from: isize, to: isize, points: *mut Rect, count: u32) -> i32;
        fn SetForegroundWindow(h: isize) -> i32;
        fn GetClientRect(h: isize, r: *mut Rect) -> i32;
        fn SetWindowRgn(h: isize, rgn: isize, redraw: i32) -> i32;
    }

    #[link(name = "gdi32")]
    extern "system" {
        fn CreateRectRgn(l: i32, t: i32, r: i32, b: i32) -> isize;
    }

    const GWL_STYLE: i32 = -16;
    const GWL_EXSTYLE: i32 = -20;
    const WS_CHILD: u32 = 0x4000_0000;
    const WS_CLIPCHILDREN: u32 = 0x0200_0000;
    const WS_FRAME: u32 = 0x8000_0000 // WS_POPUP
        | 0x2000_0000 // WS_MINIMIZE
        | 0x0100_0000 // WS_MAXIMIZE
        | 0x00C0_0000 // WS_CAPTION
        | 0x0008_0000 // WS_SYSMENU
        | 0x0004_0000 // WS_THICKFRAME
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
            if pid != search.pid || IsWindowVisible(h) == 0 || GetWindow(h, 4 /* GW_OWNER */) != 0 {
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

    /// The largest visible, unowned top-level window of `pid`.
    pub fn find(pid: u32) -> Option<Win> {
        let mut search = Search { pid, best: 0, area: 0 };
        unsafe { EnumWindows(visit, &mut search as *mut Search as isize) };
        (search.best != 0).then_some(search.best)
    }

    pub fn own_window() -> Option<Win> {
        find(std::process::id())
    }

    pub fn attach(host: Win, win: Win) -> Option<Saved> {
        unsafe {
            if IsIconic(win) != 0 || IsZoomed(win) != 0 {
                ShowWindow(win, 4 /* SW_SHOWNOACTIVATE */);
            }
            let style = GetWindowLongPtrW(win, GWL_STYLE);
            let ex = GetWindowLongPtrW(win, GWL_EXSTYLE);
            // glow paints the whole client area; clipping keeps it off DBX.
            let host_style = GetWindowLongPtrW(host, GWL_STYLE) as u32;
            SetWindowLongPtrW(host, GWL_STYLE, (host_style | WS_CLIPCHILDREN) as i32 as isize);
            SetWindowLongPtrW(win, GWL_STYLE, ((style as u32 & !WS_FRAME) | WS_CHILD) as i32 as isize);
            SetWindowLongPtrW(win, GWL_EXSTYLE, (ex as u32 & !WS_EX_FRAME) as i32 as isize);
            SetParent(win, host);
            SetWindowPos(win, 0, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
            Some((style, ex))
        }
    }

    /// DBX's client rect and window rect, both in `host` client coordinates.
    fn rects(host: Win, win: Win) -> (Rect, Rect) {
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
    pub fn place(host: Win, win: Win, [x, y, w, h]: [i32; 4]) {
        unsafe {
            // DBX's own minimize/maximize buttons act on the child window; undo them.
            if IsIconic(win) != 0 || IsZoomed(win) != 0 {
                ShowWindow(win, 4 /* SW_SHOWNOACTIVATE */);
            }
        }
        let (c, o) = rects(host, win);
        let (l, t, r, b) = (c.l - o.l, c.t - o.t, o.r - c.r, o.b - c.b);
        unsafe {
            SetWindowPos(win, 0, x - l, y - t, w + l + r, h + t + b, SWP_NOZORDER | SWP_NOACTIVATE);
            SetWindowRgn(win, CreateRectRgn(l, t, l + w, t + h), 1);
        }
    }

    /// DBX moved or resized itself (e.g. its own maximize button).
    pub fn drifted(host: Win, win: Win, [x, y, w, h]: [i32; 4]) -> bool {
        let resized = unsafe { IsIconic(win) != 0 || IsZoomed(win) != 0 };
        resized || rects(host, win).0 != Rect { l: x, t: y, r: x + w, b: y + h }
    }

    pub fn show(win: Win, on: bool) {
        unsafe { ShowWindow(win, if on { 8 /* SW_SHOWNA */ } else { 0 /* SW_HIDE */ }) };
    }

    pub fn focus(_win: Win) {}

    pub fn detach(host: Win, win: Win, (style, ex): Saved, [x, y, w, h]: [i32; 4]) {
        let mut r = Rect { l: x, t: y, r: x + w, b: y + h };
        unsafe {
            MapWindowPoints(host, 0, &mut r, 2);
            SetWindowRgn(win, 0, 1);
            SetParent(win, 0);
            let style = (style as u32 & !(WS_CHILD | 0x2000_0000 | 0x0100_0000)) | 0x1000_0000; // + WS_VISIBLE
            SetWindowLongPtrW(win, GWL_STYLE, style as i32 as isize);
            SetWindowLongPtrW(win, GWL_EXSTYLE, ex);
            SetWindowPos(win, 0, r.l, r.t, r.r - r.l, r.b - r.t, SWP_NOZORDER | SWP_FRAMECHANGED | SWP_SHOWWINDOW);
            SetForegroundWindow(win);
        }
    }

    pub fn close(win: Option<Win>, _pid: u32) -> bool {
        win.is_some_and(|w| unsafe { PostMessageW(w, 0x0010 /* WM_CLOSE */, 0, 0) } != 0)
    }
}

/// Xlib is loaded with `dlopen`, like winit does, so building glint never needs libX11 headers.
#[cfg(target_os = "linux")]
mod sys {
    use std::ffi::{c_char, c_int, c_long, c_uchar, c_uint, c_ulong, c_void};
    use std::sync::OnceLock;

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

    pub fn attach(host: Win, win: Win) -> Option<Saved> {
        let c = conn()?;
        unsafe {
            // The window manager drops its frame when the client leaves the root window.
            (c.x.XReparentWindow)(c.dpy, win, host, 0, 0);
            (c.x.XMapWindow)(c.dpy, win);
        }
        Some(())
    }

    pub fn place(_host: Win, win: Win, [x, y, w, h]: [i32; 4]) {
        if let Some(c) = conn() {
            unsafe { (c.x.XMoveResizeWindow)(c.dpy, win, x, y, w.max(1) as c_uint, h.max(1) as c_uint) };
        }
    }

    pub fn drifted(_host: Win, _win: Win, _r: [i32; 4]) -> bool {
        false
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

    pub fn close(_win: Option<Win>, pid: u32) -> bool {
        unsafe { kill(pid as c_int, 15 /* SIGTERM */) == 0 }
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod sys {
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
    pub fn attach(_host: Win, _win: Win) -> Option<Saved> {
        None
    }
    pub fn place(_host: Win, _win: Win, _r: [i32; 4]) {}
    pub fn drifted(_host: Win, _win: Win, _r: [i32; 4]) -> bool {
        false
    }
    pub fn show(_win: Win, _on: bool) {}
    pub fn focus(_win: Win) {}
    pub fn detach(_host: Win, _win: Win, _saved: Saved, _r: [i32; 4]) {}

    #[cfg(unix)]
    pub fn close(_win: Option<Win>, pid: u32) -> bool {
        extern "C" {
            fn kill(pid: i32, sig: i32) -> i32;
        }
        unsafe { kill(pid as i32, 15 /* SIGTERM */) == 0 }
    }

    #[cfg(not(unix))]
    pub fn close(_win: Option<Win>, _pid: u32) -> bool {
        false
    }
}
