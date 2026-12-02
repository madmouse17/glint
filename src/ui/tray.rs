//! The tray icon: Open glint, Start all, Stop all, a status line and Quit. Linux uses
//! StatusNotifierItem over D-Bus (no GTK); a desktop without a tray host (GNOME without the
//! AppIndicator extension) gets no icon, and closing the window quits as before.

use std::sync::mpsc::{channel, Receiver};

use eframe::egui;
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Open,
    Start,
    Stop,
    Quit,
}

enum Event {
    Menu(MenuId),
    Open,
}

struct Shown {
    _icon: TrayIcon,
    status: MenuItem,
    /// Open, Start all, Stop all, Quit.
    ids: [MenuId; 4],
}

pub struct Tray {
    shown: Option<Shown>,
    rx: Receiver<Event>,
}

impl Tray {
    /// The event handlers are process-wide and can be set once: they wake the loop, which may
    /// be running with the window hidden.
    pub fn new(ctx: &egui::Context) -> Self {
        let (tx, rx) = channel();
        let (menu_tx, menu_ctx) = (tx.clone(), ctx.clone());
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e: MenuEvent| {
            let _ = menu_tx.send(Event::Menu(e.id));
            menu_ctx.request_repaint();
        })));
        let ctx = ctx.clone();
        TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
            let open = matches!(
                e,
                TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. }
                    | TrayIconEvent::DoubleClick { button: MouseButton::Left, .. }
            );
            if open {
                let _ = tx.send(Event::Open);
                ctx.request_repaint();
            }
        }));
        Self { shown: None, rx }
    }

    pub fn shown(&self) -> bool {
        self.shown.is_some()
    }

    /// Shows or removes the icon; an error (no tray host) leaves it off.
    pub fn set(&mut self, on: bool, icon: &egui::IconData) -> Result<(), String> {
        if !on {
            self.shown = None;
            return Ok(());
        }
        if self.shown.is_some() {
            return Ok(());
        }
        if !host_available() {
            return Err(String::from("No tray on this desktop (on GNOME, install the AppIndicator extension)"));
        }
        let items = ["Open glint", "Start all", "Stop all", "Quit"].map(|label| MenuItem::new(label, true, None));
        let status = MenuItem::new("", false, None);
        let [open, start, stop, quit] = &items;
        let (sep1, sep2) = (PredefinedMenuItem::separator(), PredefinedMenuItem::separator());
        let menu = Menu::with_items(&[open, &sep1, start, stop, &status, &sep2, quit]).map_err(|e| e.to_string())?;
        let rgba = tray_icon::Icon::from_rgba(icon.rgba.clone(), icon.width, icon.height).map_err(|e| e.to_string())?;
        let tray = TrayIconBuilder::new()
            .with_icon(rgba)
            .with_tooltip("glint")
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .map_err(|e| e.to_string())?;
        self.shown = Some(Shown { _icon: tray, status, ids: items.map(|i| i.id().clone()) });
        Ok(())
    }

    pub fn set_status(&self, text: &str) {
        if let Some(shown) = &self.shown {
            if shown.status.text() != text {
                shown.status.set_text(text);
            }
        }
    }

    pub fn poll(&self) -> Option<Action> {
        loop {
            let id = match self.rx.try_recv().ok()? {
                Event::Open => return Some(Action::Open),
                Event::Menu(id) => id,
            };
            let ids = &self.shown.as_ref()?.ids;
            if let Some(i) = ids.iter().position(|x| *x == id) {
                return Some([Action::Open, Action::Start, Action::Stop, Action::Quit][i]);
            }
        }
    }
}

/// Linux: a StatusNotifierWatcher (KDE, XFCE, Cinnamon, GNOME with the extension) must own its
/// name on the session bus, or the icon would be registered with nothing to show it.
#[cfg(target_os = "linux")]
fn host_available() -> bool {
    let has = || -> zbus::Result<bool> {
        let conn = zbus::blocking::Connection::session()?;
        let name = zbus::names::BusName::try_from("org.kde.StatusNotifierWatcher")?;
        Ok(zbus::blocking::fdo::DBusProxy::new(&conn)?.name_has_owner(name)?)
    };
    has().unwrap_or(false)
}

#[cfg(not(target_os = "linux"))]
fn host_available() -> bool {
    true
}
