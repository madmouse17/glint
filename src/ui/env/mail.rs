//! Stack > Mail: glint's Mailpit inbox, read through Mailpit's REST API (v1) on 127.0.0.1.
//! Every request runs on a worker thread; the page polls every 3 s while it is shown and not
//! at all otherwise. Mail of every site arrives on the same SMTP port with nothing that names
//! the site, so there is no per-site filter.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use eframe::egui::{self, RichText, Ui};
use serde_json::{json, Value};

use super::super::icons::{self, Icon};
use super::super::theme::{self, Palette};
use super::super::{action_button, badge, card, card_title, ghost_button, open_path};
use super::logview::{icon_button, rest_height};
use super::paths::Kind;
use super::platform::{self, Pick};
use super::{fetch, EnvState};

const POLL: f64 = 3.0;
const PAGE: usize = 50;
const LIST_W: f32 = 300.0;
/// Raw source shown at most (a big attachment makes it huge); "Open in Mailpit" has all of it.
const RAW_SHOWN: usize = 256 * 1024;

// ---- HTTP ------------------------------------------------------------------------------------

/// One HTTP/1.1 request to 127.0.0.1:`port`: the status and the body.
pub fn request(port: u16, method: &str, path: &str, body: Option<&str>) -> Result<(u16, Vec<u8>), String> {
    let fail = |e: std::io::Error| format!("Mailpit on 127.0.0.1:{port}: {e}");
    let mut s = TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], port)), Duration::from_secs(2)).map_err(fail)?;
    s.set_read_timeout(Some(Duration::from_secs(10))).map_err(fail)?;
    s.set_write_timeout(Some(Duration::from_secs(10))).map_err(fail)?;
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n");
    if let Some(body) = body {
        req.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len()));
    } else {
        req.push_str("\r\n");
    }
    s.write_all(req.as_bytes()).map_err(fail)?;
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).map_err(fail)?;
    parse_response(&raw)
}

/// Status and body of a whole response; the body by `Content-Length` or chunked.
pub fn parse_response(raw: &[u8]) -> Result<(u16, Vec<u8>), String> {
    const CUT: &str = "Mailpit's answer was cut short";
    let end = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or(CUT)?;
    let head = String::from_utf8_lossy(&raw[..end]);
    let mut lines = head.split("\r\n");
    let status = lines.next().and_then(|l| l.split(' ').nth(1)).and_then(|c| c.parse().ok()).ok_or("Mailpit sent no HTTP status")?;
    let (mut chunked, mut len) = (false, None);
    for (key, value) in lines.filter_map(|l| l.split_once(':')) {
        if key.trim().eq_ignore_ascii_case("transfer-encoding") {
            chunked = value.to_ascii_lowercase().contains("chunked");
        } else if key.trim().eq_ignore_ascii_case("content-length") {
            len = value.trim().parse::<usize>().ok();
        }
    }
    let mut rest = &raw[end + 4..];
    if !chunked {
        return Ok((status, match len {
            Some(n) => rest.get(..n).ok_or(CUT)?.to_vec(),
            None => rest.to_vec(),
        }));
    }
    let mut body = Vec::new();
    loop {
        let i = rest.windows(2).position(|w| w == b"\r\n").ok_or(CUT)?;
        let size = String::from_utf8_lossy(&rest[..i]);
        let size = usize::from_str_radix(size.split(';').next().unwrap_or("").trim(), 16).map_err(|_| String::from("Mailpit sent a bad chunk size"))?;
        rest = &rest[i + 2..];
        if size == 0 {
            return Ok((status, body));
        }
        body.extend_from_slice(rest.get(..size).ok_or(CUT)?);
        rest = rest.get(size + 2..).ok_or(CUT)?;
    }
}

/// The body of a 2xx answer; Mailpit's error text otherwise.
fn api(port: u16, method: &str, path: &str, body: Option<&str>) -> Result<Vec<u8>, String> {
    let (status, body) = request(port, method, path, body)?;
    if (200..300).contains(&status) {
        Ok(body)
    } else {
        Err(format!("Mailpit answered {status}: {}", String::from_utf8_lossy(&body).trim()))
    }
}

fn get_json(port: u16, path: &str) -> Result<Value, String> {
    serde_json::from_slice(&api(port, "GET", path, None)?).map_err(|e| format!("Mailpit sent bad JSON: {e}"))
}

/// Percent-encoding for a query value or a path segment.
pub fn escape(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { char::from(b).to_string() } else { format!("%{b:02X}") })
        .collect()
}

// ---- data ------------------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    pub id: String,
    pub read: bool,
    pub from: String,
    pub subject: String,
    pub snippet: String,
    pub created: String,
    pub attachments: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct List {
    /// Every message in Mailpit, and the unread ones.
    pub total: u64,
    pub unread: u64,
    /// Messages matching the search (all of them without one).
    pub matched: u64,
    pub messages: Vec<Summary>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub id: String,
    pub name: String,
    pub ctype: String,
    pub size: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Message {
    pub id: String,
    pub from: String,
    pub to: String,
    pub cc: String,
    pub subject: String,
    pub date: String,
    pub text: String,
    pub html: String,
    pub attachments: Vec<Part>,
    /// `Name: value` lines.
    pub headers: String,
    pub raw: String,
}

fn text(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or("").to_string()
}

/// `Name <address>`, or the address alone.
fn address(v: &Value) -> String {
    match (text(v, "Name"), text(v, "Address")) {
        (name, addr) if name.is_empty() => addr,
        (name, addr) => format!("{name} <{addr}>"),
    }
}

fn addresses(v: &Value) -> String {
    v.as_array().map(|a| a.iter().map(address).collect::<Vec<_>>().join(", ")).unwrap_or_default()
}

pub fn parse_list(v: &Value) -> List {
    let messages = v["messages"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|m| Summary {
                    id: text(m, "ID"),
                    read: m["Read"].as_bool().unwrap_or(false),
                    from: address(&m["From"]),
                    subject: text(m, "Subject"),
                    snippet: text(m, "Snippet"),
                    created: text(m, "Created"),
                    attachments: m["Attachments"].as_u64().unwrap_or(0),
                })
                .collect()
        })
        .unwrap_or_default();
    List { total: v["total"].as_u64().unwrap_or(0), unread: v["unread"].as_u64().unwrap_or(0), matched: v["messages_count"].as_u64().unwrap_or(0), messages }
}

pub fn parse_message(v: &Value) -> Message {
    let parts = ["Attachments", "Inline"].iter().flat_map(|k| v[*k].as_array().cloned().unwrap_or_default());
    Message {
        id: text(v, "ID"),
        from: address(&v["From"]),
        to: addresses(&v["To"]),
        cc: addresses(&v["Cc"]),
        subject: text(v, "Subject"),
        date: text(v, "Date"),
        text: text(v, "Text"),
        html: text(v, "HTML"),
        attachments: parts.map(|a| Part { id: text(&a, "PartID"), name: text(&a, "FileName"), ctype: text(&a, "ContentType"), size: a["Size"].as_u64().unwrap_or(0) }).collect(),
        headers: String::new(),
        raw: String::new(),
    }
}

/// The newest `limit` messages, or those matching `query` (Mailpit's search syntax).
pub fn list(port: u16, query: &str, limit: usize) -> Result<List, String> {
    let path = match query.trim() {
        "" => format!("/api/v1/messages?start=0&limit={limit}"),
        q => format!("/api/v1/search?query={}&start=0&limit={limit}", escape(q)),
    };
    get_json(port, &path).map(|v| parse_list(&v))
}

/// One message with its headers and source. Mailpit marks it read.
pub fn open(port: u16, id: &str) -> Result<Message, String> {
    let base = format!("/api/v1/message/{}", escape(id));
    let mut msg = parse_message(&get_json(port, &base)?);
    let headers = get_json(port, &format!("{base}/headers"))?;
    msg.headers = headers
        .as_object()
        .map(|o| o.iter().flat_map(|(k, vals)| vals.as_array().into_iter().flatten().map(move |v| format!("{k}: {}", v.as_str().unwrap_or("")))).collect::<Vec<_>>().join("\n"))
        .unwrap_or_default();
    msg.raw = String::from_utf8_lossy(&api(port, "GET", &format!("{base}/raw"), None)?).into_owned();
    Ok(msg)
}

/// Marks messages read (or unread); no IDs means every message.
pub fn set_read(port: u16, ids: &[String], read: bool) -> Result<(), String> {
    api(port, "PUT", "/api/v1/messages", Some(&json!({ "IDs": ids, "Read": read }).to_string())).map(drop)
}

/// Deletes one message, or every message with `None`.
pub fn delete(port: u16, id: Option<&str>) -> Result<(), String> {
    let body = id.map(|id| json!({ "IDs": [id] }).to_string());
    api(port, "DELETE", "/api/v1/messages", body.as_deref()).map(drop)
}

/// Writes an attachment to `dest` (a path the user picked).
pub fn save_part(port: u16, id: &str, part: &str, dest: &Path) -> Result<(), String> {
    let bytes = api(port, "GET", &format!("/api/v1/message/{}/part/{}", escape(id), escape(part)), None)?;
    std::fs::write(dest, bytes).map_err(|e| format!("Could not write {}: {e}", dest.display()))
}

/// Seconds since 1970 of an RFC 3339 time such as `2026-12-03T15:01:30.814+07:00`.
pub fn epoch(s: &str) -> Option<i64> {
    let num = |a: usize, b: usize| s.get(a..b)?.parse::<i64>().ok();
    let (y, mo, d, h, mi, sec) = (num(0, 4)?, num(5, 7)?, num(8, 10)?, num(11, 13)?, num(14, 16)?, num(17, 19)?);
    let zone = s.get(19..)?.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let offset = match zone.as_bytes().first() {
        None | Some(b'Z') | Some(b'z') => 0,
        Some(sign) => {
            let o = (zone.get(1..3)?.parse::<i64>().ok()? * 60 + zone.get(4..6)?.parse::<i64>().ok()?) * 60;
            if *sign == b'-' {
                -o
            } else {
                o
            }
        }
    };
    // Days from the civil date (Howard Hinnant's algorithm).
    let y = if mo <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((mo + 9) % 12) + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    Some(days * 86_400 + h * 3600 + mi * 60 + sec - offset)
}

/// `now`, `5m`, `3h`, `2d` since an RFC 3339 time.
pub fn ago(created: &str, now: i64) -> String {
    match epoch(created).map(|t| now - t) {
        None => String::new(),
        Some(s) if s < 60 => String::from("now"),
        Some(s) if s < 3600 => format!("{}m", s / 60),
        Some(s) if s < 86_400 => format!("{}h", s / 3600),
        Some(s) => format!("{}d", s / 86_400),
    }
}

fn unix_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

// ---- page ------------------------------------------------------------------------------------

enum Reply {
    /// The search it was for, and the list.
    List(String, Result<List, String>),
    Open(Result<Message, String>),
    /// An action's outcome; the list is read again after it.
    Done(Result<String, String>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Text,
    Html,
    Headers,
    Raw,
}

pub struct MailView {
    tx: Sender<Reply>,
    rx: Receiver<Reply>,
    list: Option<List>,
    error: Option<String>,
    search: String,
    limit: usize,
    /// A list request is out; the time the last one went.
    listing: bool,
    polled: f64,
    sel: Option<String>,
    msg: Option<Message>,
    tab: Tab,
    list_hidden: bool,
    confirm_all: bool,
    /// The open message's Delete waits for "Delete message" or "Cancel".
    confirm_one: bool,
    /// (ok, text) of the last action.
    note: Option<(bool, String)>,
}

impl MailView {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            tx,
            rx,
            list: None,
            error: None,
            search: String::new(),
            limit: PAGE,
            listing: false,
            polled: f64::NEG_INFINITY,
            sel: None,
            msg: None,
            tab: Tab::Text,
            list_hidden: false,
            confirm_all: false,
            confirm_one: false,
            note: None,
        }
    }

    fn spawn(&self, ctx: &egui::Context, job: impl FnOnce() -> Reply + Send + 'static) {
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(job());
            ctx.request_repaint();
        });
    }

    fn act(&self, ctx: &egui::Context, job: impl FnOnce() -> Result<String, String> + Send + 'static) {
        self.spawn(ctx, move || Reply::Done(job()));
    }

    fn receive(&mut self) {
        while let Ok(reply) = self.rx.try_recv() {
            match reply {
                Reply::List(query, result) => {
                    self.listing = false;
                    match result {
                        Ok(list) => {
                            self.error = None;
                            self.list = Some(list);
                        }
                        Err(e) => self.error = Some(e),
                    }
                    // Typed on while that one was out: ask again now.
                    if query != self.search.trim() {
                        self.polled = f64::NEG_INFINITY;
                    }
                }
                Reply::Open(Ok(msg)) if self.sel.as_deref() == Some(msg.id.as_str()) => {
                    self.msg = Some(msg);
                    // The list shows it read.
                    self.polled = f64::NEG_INFINITY;
                }
                Reply::Open(Ok(_)) => {}
                Reply::Open(Err(e)) => self.note = Some((false, e)),
                Reply::Done(result) => {
                    self.note = Some(match result {
                        Ok(text) => (true, text),
                        Err(e) => (false, e),
                    });
                    self.polled = f64::NEG_INFINITY;
                }
            }
        }
    }

    fn select(&mut self, ctx: &egui::Context, port: u16, id: String) {
        self.sel = Some(id.clone());
        self.msg = None;
        self.note = None;
        self.confirm_one = false;
        self.spawn(ctx, move || Reply::Open(open(port, &id)));
    }

    /// The inbox of the Mailpit whose web UI and API listen on `port`.
    pub fn show(&mut self, ui: &mut Ui, p: &Palette, port: u16) {
        let ctx = ui.ctx().clone();
        self.receive();
        let now = ui.input(|i| i.time);
        if !self.listing && now - self.polled >= POLL {
            self.listing = true;
            self.polled = now;
            let (query, limit) = (self.search.trim().to_string(), self.limit);
            self.spawn(&ctx, move || {
                let list = list(port, &query, limit);
                Reply::List(query, list)
            });
        }
        ctx.request_repaint_after(Duration::from_secs_f64(POLL));

        let (total, unread) = self.list.as_ref().map_or((0, 0), |l| (l.total, l.unread));
        ui.horizontal_wrapped(|ui| {
            badge(ui, &format!("{unread} unread"), if unread > 0 { p.warning_fill } else { p.idle_fill }, p);
            ui.label(RichText::new(format!("{total} message(s) in Mailpit")).color(p.muted).size(11.0));
            if ghost_button(ui, "Refresh", Icon::Refresh, p).clicked() {
                self.polled = f64::NEG_INFINITY;
            }
            if unread > 0 && ghost_button(ui, "Mark all read", Icon::Check, p).clicked() {
                self.act(&ctx, move || set_read(port, &[], true).map(|()| String::from("Every message marked read")));
            }
            if ghost_button(ui, "Open Mailpit", Icon::External, p).clicked() {
                if let Err(e) = open_path(Path::new(&format!("http://127.0.0.1:{port}/"))) {
                    self.note = Some((false, e));
                }
            }
            if total > 0 && !self.confirm_all && ghost_button(ui, "Delete all…", Icon::Trash, p).clicked() {
                self.confirm_all = true;
            }
        });
        if self.confirm_all {
            ui.horizontal_wrapped(|ui| {
                badge(ui, "Confirm", p.danger_fill, p);
                ui.label(RichText::new(format!("Delete all {total} message(s) in Mailpit? They are gone for good.")).color(p.text).size(11.0));
                if action_button(ui, "Delete all", Icon::Trash, true, p, true).clicked() {
                    self.confirm_all = false;
                    self.sel = None;
                    self.msg = None;
                    self.act(&ctx, move || delete(port, None).map(|()| String::from("Every message deleted")));
                }
                if ghost_button(ui, "Cancel", Icon::Close, p).clicked() {
                    self.confirm_all = false;
                }
            });
        }
        for (ok, text) in self.note.iter().map(|(ok, t)| (*ok, t)).chain(self.error.iter().map(|e| (false, e))) {
            ui.add(egui::Label::new(RichText::new(text).color(if ok { p.success } else { p.danger }).size(11.0)).wrap());
        }
        ui.add_space(6.0);

        let height = rest_height(ui);
        let mut pick = None;
        ui.horizontal_top(|ui| {
            if self.list_hidden && icon_button(ui, Icon::ArrowRight, "Show the message list", p).clicked() {
                self.list_hidden = false;
            }
            if !self.list_hidden {
                ui.allocate_ui_with_layout(egui::vec2(LIST_W, height), egui::Layout::top_down(egui::Align::Min), |ui| {
                    card(ui, p, |ui| {
                        ui.set_width(ui.available_width());
                        pick = self.list_ui(ui, p);
                    });
                });
            }
            ui.vertical(|ui| {
                card(ui, p, |ui| {
                    // The card's raised edge sits outside its rect: keep it inside the page.
                    ui.set_width(ui.available_width() - theme::DEPTH);
                    self.message_ui(ui, p, port, &ctx);
                });
            });
        });
        if let Some(id) = pick {
            self.select(&ctx, port, id);
        }
    }

    /// The left column; returns the message clicked.
    fn list_ui(&mut self, ui: &mut Ui, p: &Palette) -> Option<String> {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Inbox").color(p.text).font(theme::bold(12.5)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icon_button(ui, Icon::ArrowLeft, "Hide the message list", p).clicked() {
                    self.list_hidden = true;
                }
            });
        });
        ui.add_space(4.0);
        let search = egui::TextEdit::singleline(&mut self.search).margin(egui::Margin::symmetric(8, 5)).desired_width(f32::INFINITY).hint_text("Search: from:x subject:y is:unread");
        if ui.add(search).changed() {
            self.limit = PAGE;
            self.polled = f64::NEG_INFINITY;
        }
        ui.add_space(4.0);
        let Some(list) = &self.list else {
            ui.label(RichText::new("Loading…").color(p.faint).size(11.0));
            return None;
        };
        if list.messages.is_empty() {
            let empty = if self.search.trim().is_empty() { "No mail yet. Mail your sites send to Mailpit's SMTP port shows up here." } else { "Nothing matches the search." };
            ui.add(egui::Label::new(RichText::new(empty).color(p.faint).size(11.0)).wrap());
            return None;
        }
        let now = unix_now();
        let mut pick = None;
        let mut more = false;
        egui::ScrollArea::vertical().id_salt("mail-list").max_height(rest_height(ui)).auto_shrink([false, true]).show(ui, |ui| {
            for m in &list.messages {
                let selected = self.sel.as_deref() == Some(m.id.as_str());
                let row = egui::Frame::new()
                    .fill(if selected { p.hover } else { egui::Color32::TRANSPARENT })
                    .corner_radius(8)
                    .inner_margin(egui::Margin::symmetric(6, 4))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let strong = |t: &str, size: f32| if m.read { RichText::new(t).color(p.text).size(size) } else { RichText::new(t).color(p.text).font(theme::bold(size)) };
                        ui.horizontal(|ui| {
                            let (dot, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                            if !m.read {
                                ui.painter().circle_filled(dot.center(), 4.0, p.accent);
                            }
                            let w = (ui.available_width() - 64.0).max(20.0);
                            ui.allocate_ui_with_layout(egui::vec2(w, 16.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                ui.add(egui::Label::new(strong(&m.from, 11.5)).truncate().selectable(false));
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(RichText::new(ago(&m.created, now)).color(p.faint).size(10.5));
                                if m.attachments > 0 {
                                    let (r, resp) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
                                    icons::paint(ui.painter(), r, Icon::File, p.muted, 1.4);
                                    resp.on_hover_text(format!("{} attachment(s)", m.attachments));
                                }
                            });
                        });
                        let subject = if m.subject.is_empty() { "(no subject)" } else { m.subject.as_str() };
                        ui.add(egui::Label::new(strong(subject, 11.5)).truncate().selectable(false));
                        if !m.snippet.is_empty() {
                            ui.add(egui::Label::new(RichText::new(&m.snippet).color(p.faint).size(10.5)).truncate().selectable(false));
                        }
                    })
                    .response
                    .interact(egui::Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                if row.clicked() {
                    pick = Some(m.id.clone());
                }
            }
            if (list.messages.len() as u64) < list.matched {
                ui.add_space(4.0);
                ui.label(RichText::new(format!("{} of {} shown", list.messages.len(), list.matched)).color(p.faint).size(10.5));
                more = ghost_button(ui, "Load more", Icon::Plus, p).clicked();
            }
        });
        if more {
            self.limit += PAGE;
            self.polled = f64::NEG_INFINITY;
        }
        pick
    }

    /// The right column: the selected message.
    fn message_ui(&mut self, ui: &mut Ui, p: &Palette, port: u16, ctx: &egui::Context) {
        let Some(sel) = self.sel.clone() else {
            card_title(ui, "Mail", "Pick a message on the left. Opening one marks it read.", p);
            return;
        };
        let Some(msg) = self.msg.as_ref().filter(|m| m.id == sel) else {
            ui.label(RichText::new("Loading the message…").color(p.faint).size(11.0));
            return;
        };
        let subject = if msg.subject.is_empty() { "(no subject)" } else { msg.subject.as_str() };
        ui.add(egui::Label::new(RichText::new(subject).color(p.text).font(theme::bold(15.5))).wrap());
        ui.add_space(4.0);
        for (key, value) in [("From", &msg.from), ("To", &msg.to), ("Cc", &msg.cc), ("Date", &msg.date)] {
            if value.is_empty() && key == "Cc" {
                continue;
            }
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(egui::vec2(44.0, 16.0), egui::Layout::left_to_right(egui::Align::Min), |ui| {
                    ui.set_width(44.0);
                    ui.label(RichText::new(key).color(p.muted).size(11.0));
                });
                ui.vertical(|ui| ui.add(egui::Label::new(RichText::new(value).color(p.text).size(11.5)).wrap()));
            });
        }
        ui.add_space(6.0);
        let mut delete_it = false;
        ui.horizontal_wrapped(|ui| {
            if ghost_button(ui, "Open in Mailpit", Icon::External, p).clicked() {
                if let Err(e) = open_path(Path::new(&format!("http://127.0.0.1:{port}/view/{}", escape(&msg.id)))) {
                    self.note = Some((false, e));
                }
            }
            if !self.confirm_one && ghost_button(ui, "Delete", Icon::Trash, p).clicked() {
                self.confirm_one = true;
            }
        });
        if self.confirm_one {
            ui.horizontal_wrapped(|ui| {
                badge(ui, "Confirm", p.danger_fill, p);
                ui.label(RichText::new("Delete this message from Mailpit? It is gone for good.").color(p.text).size(11.0));
                if action_button(ui, "Delete message", Icon::Trash, true, p, true).clicked() {
                    self.confirm_one = false;
                    delete_it = true;
                }
                if ghost_button(ui, "Cancel", Icon::Close, p).clicked() {
                    self.confirm_one = false;
                }
            });
        }
        if !msg.attachments.is_empty() {
            ui.add_space(4.0);
            for part in &msg.attachments {
                ui.horizontal_wrapped(|ui| {
                    let name = if part.name.is_empty() { format!("part {}", part.id) } else { part.name.clone() };
                    ui.label(RichText::new(format!("{name}  ({}, {})", part.ctype, fetch::human_size(part.size))).color(p.text).size(11.0));
                    if ghost_button(ui, "Save as…", Icon::Download, p).clicked() {
                        let (id, part_id) = (msg.id.clone(), part.id.clone());
                        self.act(ctx, move || match platform::pick(Pick::Save { title: "Save attachment" }, &name)? {
                            Some(dest) => save_part(port, &id, &part_id, &dest).map(|()| format!("Saved {}", dest.display())),
                            None => Ok(String::from("Not saved")),
                        });
                    }
                });
            }
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            for (tab, label) in [(Tab::Text, "Text"), (Tab::Html, "HTML source"), (Tab::Headers, "Headers"), (Tab::Raw, "Raw")] {
                ui.selectable_value(&mut self.tab, tab, label);
            }
        });
        ui.add_space(4.0);
        let body: String = match self.tab {
            Tab::Text if msg.text.is_empty() => String::from("(no plain-text part)"),
            Tab::Text => msg.text.clone(),
            Tab::Html if msg.html.is_empty() => String::from("(no HTML part)"),
            Tab::Html => msg.html.clone(),
            Tab::Headers => msg.headers.clone(),
            Tab::Raw if msg.raw.len() > RAW_SHOWN => {
                let cut = (0..=RAW_SHOWN).rev().find(|i| msg.raw.is_char_boundary(*i)).unwrap_or(0);
                format!("{}\n\n… {} more; Open in Mailpit shows all of it.", &msg.raw[..cut], fetch::human_size((msg.raw.len() - cut) as u64))
            }
            Tab::Raw => msg.raw.clone(),
        };
        egui::ScrollArea::vertical().id_salt("mail-body").max_height(rest_height(ui)).auto_shrink([false, true]).show(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(body).color(p.text).font(egui::FontId::monospace(11.0))).wrap());
        });
        if delete_it {
            self.sel = None;
            self.msg = None;
            self.act(ctx, move || delete(port, Some(&sel)).map(|()| String::from("Message deleted")));
        }
    }
}

impl EnvState {
    pub fn show_mail(&mut self, ui: &mut Ui, p: &Palette) {
        let ver = self.active(Kind::Mailpit);
        if ver.as_deref().is_some_and(|v| self.version_running(Kind::Mailpit, v)) {
            let port = self.port("mailpit_ui");
            self.mail_view.show(ui, p, port);
            return;
        }
        let (mut install, mut start) = (false, false);
        card(ui, p, |ui| {
            ui.set_width(ui.available_width() - theme::DEPTH);
            card_title(ui, "Mailpit", "Mailpit catches the mail your sites send and keeps it in a local inbox, shown here.", p);
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| match &ver {
                None => {
                    ui.label(RichText::new("Mailpit is not installed.").color(p.muted).size(11.5));
                    match self.job_status(Kind::Mailpit) {
                        Some(status) => {
                            ui.label(RichText::new(format!("Installing {status}")).color(p.muted).size(11.5));
                        }
                        None => install = action_button(ui, "Install Mailpit", Icon::Download, true, p, self.job.is_none()).clicked(),
                    }
                }
                Some(ver) => {
                    ui.label(RichText::new(format!("Mailpit {ver} is installed but not running.")).color(p.muted).size(11.5));
                    start = action_button(ui, "Start Mailpit", Icon::Play, true, p, true).clicked();
                }
            });
            if let Some((false, text)) = &self.mail_view.note {
                ui.label(RichText::new(text).color(p.danger).size(11.0));
            }
        });
        let result = match &ver {
            None if install => self.install_latest(Kind::Mailpit),
            Some(ver) if start => self.start_engine(Kind::Mailpit, ver),
            _ => return,
        };
        self.mail_view.note = result.err().map(|e| (false, e));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn responses_by_length_and_chunks() {
        let plain = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 5\r\n\r\nhello trailing";
        assert_eq!(parse_response(plain).unwrap(), (200, b"hello".to_vec()));
        let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nWiki\r\n6;x=y\r\npedia \r\n0\r\n\r\n";
        assert_eq!(parse_response(chunked).unwrap(), (200, b"Wikipedia ".to_vec()));
        assert_eq!(parse_response(b"HTTP/1.1 404 Not Found\r\n\r\nmessage not found").unwrap(), (404, b"message not found".to_vec()));
        assert!(parse_response(b"HTTP/1.1 200 OK\r\nContent-Length: 50\r\n\r\nshort").is_err());
        assert!(parse_response(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n9\r\nabc").is_err());
        assert!(parse_response(b"HTTP/1.1 200").is_err());
        assert_eq!(escape("subject:\"Pesanan #12\" – ✓"), "subject%3A%22Pesanan%20%2312%22%20%E2%80%93%20%E2%9C%93");
    }

    #[test]
    fn times() {
        assert_eq!(epoch("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(epoch("2026-12-03T15:01:30.814+07:00"), Some(1_796_284_890));
        assert_eq!(epoch("2026-12-03T08:01:30Z"), epoch("2026-12-03T03:31:30-04:30"));
        assert_eq!(epoch("2000-03-01T00:00:00Z"), Some(951_868_800));
        assert_eq!(epoch("garbage"), None);
        let t = epoch("2026-12-03T08:00:00Z").unwrap();
        assert_eq!([ago("2026-12-03T08:00:00Z", t + 5), ago("2026-12-03T08:00:00Z", t + 300), ago("2026-12-03T08:00:00Z", t + 7200), ago("2026-12-03T08:00:00Z", t + 3 * 86_400)], ["now", "5m", "2h", "3d"]);
    }

    /// Mailpit 1.34.1's answers, as captured from a running one.
    const LIST: &str = r#"{"total":2,"unread":1,"count":2,"messages_count":2,"messages_unread":1,"start":0,"tags":[],"messages":[{"ID":"6qhet1BoQHmj3TyTvbUpyj","MessageID":"5g8f@mailpit","Read":false,"From":{"Name":"Al","Address":"a@x.test"},"To":[{"Name":"","Address":"b@y.test"}],"Cc":null,"Bcc":null,"ReplyTo":[],"Subject":"hi","Created":"2026-12-03T15:01:30.814+07:00","Username":"","Tags":[],"Size":561,"Attachments":1,"Snippet":"body"},{"ID":"x2","Read":true,"From":{"Name":"","Address":"shop@shop.test"},"To":null,"Subject":"","Created":"2026-12-03T15:00:00+07:00","Attachments":0,"Snippet":""}]}"#;

    #[test]
    fn list_and_message_json() {
        let list = parse_list(&serde_json::from_str(LIST).unwrap());
        assert_eq!((list.total, list.unread, list.matched, list.messages.len()), (2, 1, 2, 2));
        assert_eq!(list.messages[0], Summary { id: "6qhet1BoQHmj3TyTvbUpyj".into(), read: false, from: "Al <a@x.test>".into(), subject: "hi".into(), snippet: "body".into(), created: "2026-12-03T15:01:30.814+07:00".into(), attachments: 1 });
        assert_eq!((list.messages[1].from.as_str(), list.messages[1].read), ("shop@shop.test", true));
        let msg = r#"{"ID":"m1","From":{"Name":"Shop","Address":"shop@shop.test"},"To":[{"Name":"","Address":"dev@example.test"},{"Name":"Ops","Address":"ops@example.test"}],"Cc":null,"Subject":"Pesanan #12 – ✓","Date":"2026-12-03T15:01:30+07:00","Text":"t","HTML":"<b>h</b>","Attachments":[{"PartID":"2","FileName":"invoice.txt","ContentType":"text/plain","Size":12}],"Inline":[{"PartID":"3","FileName":"logo.png","ContentType":"image/png","Size":99}]}"#;
        let m = parse_message(&serde_json::from_str(msg).unwrap());
        assert_eq!((m.to.as_str(), m.cc.as_str(), m.subject.as_str()), ("dev@example.test, Ops <ops@example.test>", "", "Pesanan #12 – ✓"));
        assert_eq!(m.attachments.iter().map(|a| (a.id.as_str(), a.name.as_str())).collect::<Vec<_>>(), [("2", "invoice.txt"), ("3", "logo.png")]);
    }

    /// Renders the page `frames` times at `width`; the rightmost shape and every text shown.
    fn render(view: &mut MailView, width: f32, frames: usize) -> (f32, String) {
        let ctx = egui::Context::default();
        let settings = super::super::super::config::Settings::default();
        theme::install_fonts(&ctx);
        theme::apply(&ctx, &settings);
        let p = Palette::from_settings(&settings);
        let input = || egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 900.0))), ..Default::default() };
        let (mut right, mut text) = (0.0f32, String::new());
        for _ in 0..frames {
            let mut out = ctx.run_ui(input(), |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| view.show(ui, &p, 1));
            });
            out.textures_delta.clear();
            right = out.shapes.iter().map(|s| s.shape.visual_bounding_rect().right()).filter(|x| x.is_finite()).fold(0.0, f32::max);
            text = out.shapes.iter().filter_map(|s| match &s.shape { egui::epaint::Shape::Text(t) => Some(t.galley.job.text.clone()), _ => None }).collect::<Vec<_>>().join("\n");
        }
        (right, text)
    }

    /// The page with messages loaded and one open stays inside the page width, with the list
    /// shown or folded away; From and Subject reach the screen.
    #[test]
    fn mail_page_fits_width() {
        let mut view = MailView::new();
        // No polling: port 1 is never asked.
        view.polled = f64::INFINITY;
        let long = "a-very-long-sender-name-that-does-not-fit@a-rather-long-host-name-for-testing.test";
        let mut list = parse_list(&serde_json::from_str(LIST).unwrap());
        list.messages[1].from = long.into();
        list.messages[1].subject = "Pesanan #12 – ✓ and a subject far too long to fit in the list column of the page".into();
        list.matched = 120;
        view.list = Some(list);
        let raw = format!("Subject: x\r\nX-Long: {}\r\n\r\n{}", "y".repeat(400), "body line ".repeat(200));
        view.msg = Some(Message {
            id: "6qhet1BoQHmj3TyTvbUpyj".into(),
            from: "Al <a@x.test>".into(),
            to: format!("{long}, dev@example.test"),
            subject: "hi there".into(),
            date: "2026-12-03T15:01:30+07:00".into(),
            text: "Halo,\npesanan Anda sudah kami terima. ".repeat(30) + &"z".repeat(300),
            attachments: vec![Part { id: "2".into(), name: "invoice-2026-12-03-with-a-long-name.pdf".into(), ctype: "application/pdf".into(), size: 48_213 }],
            raw: raw.clone(),
            ..Message::default()
        });
        view.sel = Some("6qhet1BoQHmj3TyTvbUpyj".into());
        for (w, hidden, tab) in [(800.0f32, false, Tab::Text), (1280.0, false, Tab::Text), (800.0, true, Tab::Text), (800.0, false, Tab::Raw)] {
            view.list_hidden = hidden;
            view.tab = tab;
            let (right, text) = render(&mut view, w, 3);
            println!("width {w}, list hidden {hidden}: rightmost shape at {right}");
            assert!(right <= w + 0.5, "width {w}, list hidden {hidden}: content reaches {right}");
            assert_eq!(text.contains("Inbox"), !hidden, "{text}");
            assert!(text.contains("hi there") && text.contains("Al <a@x.test>") && text.contains("1 unread"), "{text}");
            assert_eq!(text.contains("Pesanan #12"), !hidden, "{text}");
            assert!(text.contains("Save as…") && text.contains(if tab == Tab::Raw { "X-Long" } else { "pesanan Anda" }), "{text}");
            assert!(text.contains("Delete") && !text.contains("Delete message"), "{text}");
        }
        // Delete asks first: the confirm row replaces the button and fits too.
        view.confirm_one = true;
        let (right, text) = render(&mut view, 800.0, 3);
        assert!(right <= 800.5, "confirm row reaches {right}");
        assert!(text.contains("Delete message") && text.contains("gone for good") && text.contains("Cancel"), "{text}");
        assert!(view.sel.is_some() && view.confirm_one, "showing the question deletes nothing");
        assert!(view.rx.try_recv().is_err(), "nothing was requested");
    }

    // ---- real Mailpit ----------------------------------------------------------------------

    /// Reads one SMTP reply (all its lines); returns its code.
    fn reply(r: &mut impl std::io::BufRead) -> String {
        loop {
            let mut line = String::new();
            r.read_line(&mut line).unwrap();
            if line.len() < 4 || line.as_bytes()[3] != b'-' {
                return line.get(..3).unwrap_or("").to_string();
            }
        }
    }

    /// A tiny SMTP client: one message (headers and body as given), the reply code of every step.
    fn send_mail(port: u16, from: &str, data: &str) -> Vec<String> {
        let mut w = TcpStream::connect(("127.0.0.1", port)).unwrap();
        w.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut r = std::io::BufReader::new(w.try_clone().unwrap());
        let mut codes = vec![reply(&mut r)];
        let data = format!("{}\r\n.", data.replace("\n", "\r\n"));
        for cmd in ["EHLO glint.test", &format!("MAIL FROM:<{from}>"), "RCPT TO:<dev@example.test>", "DATA", &data, "QUIT"] {
            write!(w, "{cmd}\r\n").unwrap();
            codes.push(reply(&mut r));
        }
        codes
    }

    /// `=?UTF-8?Q?…?=` for a header.
    fn q_word(s: &str) -> String {
        let body: String = s.bytes().map(|b| if b.is_ascii_alphanumeric() { char::from(b).to_string() } else if b == b' ' { String::from("_") } else { format!("={b:02X}") }).collect();
        format!("=?UTF-8?Q?{body}?=")
    }

    /// Mailpit for real on a scratch root (`%TEMP%\glint-mail\real`, APPDATA/LOCALAPPDATA/HOME
    /// there): installed through glint and started from the Mail page's card; three mails sent
    /// over SMTP (an attachment, HTML only, a UTF-8 subject); list, search, open, mark read,
    /// attachment save, delete and delete all through the API; the page rendered with them at
    /// 800 and 1280 px.
    #[test]
    #[ignore]
    fn real_mailpit_inbox() {
        use super::super::super::config::{config_dir, Settings};
        use super::super::super::services::port_open;
        use super::super::scratch;
        let temp = scratch::root("x").parent().and_then(Path::parent).unwrap().to_path_buf();
        let root = temp.join("glint-mail").join("real");
        let config = root.join("config");
        std::fs::create_dir_all(&config).unwrap();
        for var in ["APPDATA", "LOCALAPPDATA", "XDG_CONFIG_HOME", "XDG_DATA_HOME"] {
            std::env::set_var(var, &config);
        }
        if !cfg!(windows) {
            std::env::set_var("HOME", root.join("home"));
        }
        let free = || std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let (smtp, web) = (free(), free());
        let mut settings = Settings::default();
        settings.env_root = root.join("data").display().to_string();
        settings.env_autostart = false;
        settings.set_port("mailpit_smtp", smtp);
        settings.set_port("mailpit_ui", web);
        let mut env = EnvState::load(&settings);
        assert!(env.paths.root.starts_with(&root) && config_dir().starts_with(&root));

        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        theme::apply(&ctx, &settings);
        let p = Palette::from_settings(&settings);
        let page = |env: &mut EnvState, width: f32| {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 900.0))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| env.show_mail(ui, &p));
            });
            out.textures_delta.clear();
            let right = out.shapes.iter().map(|s| s.shape.visual_bounding_rect().right()).filter(|x| x.is_finite()).fold(0.0, f32::max);
            let text = out.shapes.iter().filter_map(|s| match &s.shape { egui::epaint::Shape::Text(t) => Some(t.galley.job.text.clone()), _ => None }).collect::<Vec<_>>().join("\n");
            (right, text)
        };

        if env.active(Kind::Mailpit).is_none() {
            let (_, text) = page(&mut env, 1280.0);
            assert!(text.contains("Mailpit is not installed") && text.contains("Install Mailpit"), "{text}");
            env.install_latest(Kind::Mailpit).unwrap();
            scratch::wait(&mut env, "Mailpit install", 900, |e| e.job.is_none());
            assert!(env.last_error.is_none(), "{:?}", env.last_error);
        }
        let ver = env.active(Kind::Mailpit).unwrap();
        println!("Mailpit {ver} at {}", env.active_exe(Kind::Mailpit).unwrap().display());
        let (_, text) = page(&mut env, 1280.0);
        assert!(text.contains("is installed but not running") && text.contains("Start Mailpit"), "{text}");
        env.start_engine(Kind::Mailpit, &ver).unwrap();
        scratch::wait(&mut env, "Mailpit ports", 30, |_| port_open(smtp) && port_open(web));
        delete(web, None).unwrap();

        let utf8 = "Pesanan #12 – ✓";
        let mails = [
            ("shop@shop.test", "From: Shop <shop@shop.test>\nTo: dev@example.test\nSubject: Invoice attached\nMIME-Version: 1.0\nContent-Type: multipart/mixed; boundary=\"b1\"\n\n--b1\nContent-Type: text/plain; charset=utf-8\n\nYour invoice is attached.\n--b1\nContent-Type: text/plain; name=\"invoice.txt\"\nContent-Disposition: attachment; filename=\"invoice.txt\"\n\nINVOICE 12: 150000 IDR\n--b1--"),
            ("news@blog.test", "From: news@blog.test\nTo: dev@example.test\nSubject: HTML only\nMIME-Version: 1.0\nContent-Type: text/html; charset=utf-8\n\n<html><body><p>Hello <b>reader</b></p></body></html>"),
            ("toko@toko.test", &format!("From: Toko <toko@toko.test>\nTo: dev@example.test\nSubject: {}\nMIME-Version: 1.0\nContent-Type: text/plain; charset=utf-8\nContent-Transfer-Encoding: 8bit\n\nPesanan Anda sudah diterima ✓", q_word(utf8))),
        ];
        for (from, data) in &mails {
            let codes = send_mail(smtp, from, data);
            println!("SMTP {from}: {}", codes.join(" "));
            assert_eq!(codes, ["220", "250", "250", "250", "354", "250", "221"]);
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let all = loop {
            let l = list(web, "", PAGE).unwrap();
            if l.total == 3 || std::time::Instant::now() > deadline {
                break l;
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        for m in &all.messages {
            println!("list: {:?} from {:?} read {} attachments {} snippet {:?} created {}", m.subject, m.from, m.read, m.attachments, m.snippet, m.created);
        }
        assert_eq!((all.total, all.unread, all.messages.len()), (3, 3, 3));
        let find = |s: &str| all.messages.iter().find(|m| m.subject == s).unwrap_or_else(|| panic!("no {s}")).clone();
        let (inv, html, toko) = (find("Invoice attached"), find("HTML only"), find(utf8));
        assert_eq!((inv.attachments, inv.from.as_str()), (1, "Shop <shop@shop.test>"));
        assert!(epoch(&toko.created).is_some_and(|t| (unix_now() - t).abs() < 120), "{}", toko.created);

        let hits = list(web, "subject:Pesanan", PAGE).unwrap();
        let none = list(web, "from:nobody@nowhere.test", PAGE).unwrap();
        let utf8_hits = list(web, "✓", PAGE).unwrap();
        println!("search subject:Pesanan -> {:?}; from:nobody -> {}; \"✓\" -> {}", hits.messages.iter().map(|m| &m.subject).collect::<Vec<_>>(), none.matched, utf8_hits.matched);
        assert_eq!((hits.matched, hits.messages[0].id.as_str(), none.matched), (1, toko.id.as_str(), 0));

        let m = open(web, &inv.id).unwrap();
        println!("open: from {:?} to {:?} date {:?} text {:?} attachments {:?}", m.from, m.to, m.date, m.text.trim(), m.attachments);
        println!("headers:\n{}", m.headers);
        assert!(m.text.contains("Your invoice is attached") && m.to == "dev@example.test" && m.headers.contains("Subject: Invoice attached"), "{m:?}");
        assert!(m.raw.contains("Content-Disposition: attachment; filename=\"invoice.txt\""), "{}", m.raw);
        assert_eq!(m.attachments.iter().map(|a| (a.name.as_str(), a.ctype.as_str())).collect::<Vec<_>>(), [("invoice.txt", "text/plain")]);
        let after_open = list(web, "", PAGE).unwrap();
        println!("unread after opening one: {}", after_open.unread);
        assert_eq!(after_open.unread, 2, "opening marks read");
        let h = open(web, &html.id).unwrap();
        println!("HTML-only: html {:?}; text Mailpit derived: {:?}", h.html, h.text.trim());
        assert!(h.html.contains("<b>reader</b>"), "{h:?}");
        let t = open(web, &toko.id).unwrap();
        assert!(t.subject == utf8 && t.text.contains("diterima ✓") && t.from == "Toko <toko@toko.test>", "{t:?}");

        set_read(web, &[toko.id.clone(), html.id.clone()], false).unwrap();
        let unread_two = list(web, "", PAGE).unwrap().unread;
        set_read(web, &[toko.id.clone()], true).unwrap();
        let unread_one = list(web, "", PAGE).unwrap().unread;
        set_read(web, &[], true).unwrap();
        let unread_none = list(web, "", PAGE).unwrap().unread;
        println!("mark read: unread {unread_two} -> {unread_one} -> {unread_none}");
        assert_eq!((unread_two, unread_one, unread_none), (2, 1, 0));
        set_read(web, &[toko.id.clone()], false).unwrap();

        let saved = root.join("saved");
        std::fs::create_dir_all(&saved).unwrap();
        let dest = saved.join("invoice.txt");
        save_part(web, &inv.id, &m.attachments[0].id, &dest).unwrap();
        let bytes = std::fs::read_to_string(&dest).unwrap();
        println!("attachment saved to {}: {:?}", dest.display(), bytes.trim());
        assert_eq!(bytes.trim(), "INVOICE 12: 150000 IDR");
        assert!(open(web, "no-such-id").unwrap_err().contains("404"));

        // The page with the real inbox: list loaded by its worker, then a message opened.
        let wait_page = |env: &mut EnvState, width: f32, done: &dyn Fn(&EnvState, &str) -> bool| {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            loop {
                let (right, text) = page(env, width);
                if done(env, &text) || std::time::Instant::now() > deadline {
                    return (right, text);
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        };
        let (_, text) = wait_page(&mut env, 1280.0, &|e, _| e.mail_view.list.as_ref().is_some_and(|l| l.total == 3));
        assert!(text.contains("1 unread") && text.contains(utf8) && text.contains("Shop <shop@shop.test>"), "{text}");
        env.mail_view.select(&ctx, web, toko.id.clone());
        for (w, hidden) in [(800.0f32, false), (1280.0, false), (800.0, true)] {
            env.mail_view.list_hidden = hidden;
            let (right, text) = wait_page(&mut env, w, &|e, t| e.mail_view.msg.is_some() && t.contains("diterima"));
            println!("page width {w}, list hidden {hidden}: rightmost shape at {right}");
            assert!(right <= w + 0.5, "width {w}: content reaches {right}");
            assert!(text.contains(utf8) && text.contains("Toko <toko@toko.test>") && text.contains("diterima ✓"), "{text}");
            assert_eq!(text.contains("Invoice attached"), !hidden, "{text}");
        }
        let (_, text) = wait_page(&mut env, 1280.0, &|e, _| e.mail_view.list.as_ref().is_some_and(|l| l.unread == 0));
        assert!(text.contains("0 unread"), "the page marked the opened message read: {text}");

        delete(web, Some(&html.id)).unwrap();
        let left = list(web, "", PAGE).unwrap();
        println!("after delete one: {} left", left.total);
        assert!(left.total == 2 && left.messages.iter().all(|m| m.id != html.id));
        delete(web, None).unwrap();
        let empty = list(web, "", PAGE).unwrap();
        println!("after delete all: {} left", empty.total);
        assert_eq!(empty.total, 0);

        env.stop_engine(Kind::Mailpit, &ver);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while port_open(smtp) && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(!env.version_running(Kind::Mailpit, &ver) && !port_open(smtp));
        println!("Mailpit stopped");
    }
}
