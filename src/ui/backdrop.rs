//! Window background: built-in procedural cartoon scenes or a user image, under a readability scrim.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver};

use eframe::egui::{
    self, pos2, vec2, Color32, ColorImage, Mesh, Painter, Pos2, Rect, Shape, Stroke, TextureHandle,
    TextureOptions,
};

use super::config::Settings;
use super::theme;

/// Longest side of a decoded background before it becomes a texture.
const MAX_SIDE: u32 = 2560;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scene {
    Sky,
    Night,
    Candy,
}

impl Scene {
    pub const ALL: [Self; 3] = [Self::Sky, Self::Night, Self::Candy];

    pub fn label(self) -> &'static str {
        match self {
            Self::Sky => "Sky",
            Self::Night => "Night",
            Self::Candy => "Candy",
        }
    }

    pub fn setting(self) -> &'static str {
        match self {
            Self::Sky => "builtin:sky",
            Self::Night => "builtin:night",
            Self::Candy => "builtin:candy",
        }
    }

    /// Fills covering at least ~1% of the scene, for the scrim floor. Like the 1st/99th percentile
    /// used for images, smaller marks (outlines, stars, the moon) are left out.
    fn fills(self) -> &'static [Color32] {
        match self {
            Self::Sky => &[SKY_TOP, SKY_BOTTOM, CLOUD, SUN, HILL_BACK, HILL_FRONT],
            Self::Night => &[NIGHT_TOP, NIGHT_BOTTOM, NIGHT_HILL],
            Self::Candy => &[CANDY_TOP, CANDY_BOTTOM, CLOUD, BLOBS[0], BLOBS[1], BLOBS[2], BLOBS[3], BLOBS[4]],
        }
    }
}

const SKY_TOP: Color32 = Color32::from_rgb(0x9E, 0xD8, 0xFF);
const SKY_BOTTOM: Color32 = Color32::from_rgb(0xFF, 0xF1, 0xDA);
const CLOUD: Color32 = Color32::WHITE;
const SUN: Color32 = Color32::from_rgb(0xFF, 0xC9, 0x3C);
const HILL_BACK: Color32 = Color32::from_rgb(0xA8, 0xE6, 0xB8);
const HILL_FRONT: Color32 = Color32::from_rgb(0x7D, 0xD8, 0x9A);
const NIGHT_TOP: Color32 = Color32::from_rgb(0x1F, 0x1A, 0x3D);
const NIGHT_BOTTOM: Color32 = Color32::from_rgb(0x3E, 0x2F, 0x6B);
const MOON: Color32 = Color32::from_rgb(0xD9, 0xCF, 0xF5);
const NIGHT_HILL: Color32 = Color32::from_rgb(0x2A, 0x23, 0x50);
const STAR: Color32 = Color32::from_rgb(0xFF, 0xF6, 0xE5);
const CANDY_TOP: Color32 = Color32::from_rgb(0xFF, 0xD9, 0xEA);
const CANDY_BOTTOM: Color32 = Color32::from_rgb(0xE4, 0xDA, 0xFF);
const BLOBS: [Color32; 5] = [
    Color32::from_rgb(0xA6, 0xCB, 0xFF),
    Color32::from_rgb(0x9E, 0xED, 0xCB),
    Color32::from_rgb(0xFF, 0xE4, 0x9D),
    Color32::from_rgb(0xFF, 0xB5, 0xCE),
    Color32::from_rgb(0xD3, 0xBD, 0xF5),
];

enum Source {
    None,
    Scene(Scene),
    File(PathBuf),
}

fn auto_scene(settings: &Settings) -> Scene {
    if settings.dark { Scene::Night } else { Scene::Sky }
}

fn source(settings: &Settings) -> Source {
    match settings.bg_image.as_str() {
        "" => Source::Scene(auto_scene(settings)),
        "none" => Source::None,
        value => match value.strip_prefix("builtin:") {
            Some(id) => Source::Scene(
                Scene::ALL.into_iter().find(|s| s.setting() == value || s.label().eq_ignore_ascii_case(id)).unwrap_or(auto_scene(settings)),
            ),
            None => Source::File(PathBuf::from(value)),
        },
    }
}

/// True when `bg_image` names a user file rather than a built-in choice.
pub fn is_custom(value: &str) -> bool {
    !value.is_empty() && value != "none" && !value.starts_with("builtin:")
}

pub fn is_image(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| ["png", "jpg", "jpeg", "webp"].contains(&e.to_ascii_lowercase().as_str()))
}

type Decoded = Result<(ColorImage, [f32; 2]), String>;

#[derive(Default)]
pub struct Backdrop {
    key: String,
    /// Texture plus the 1st/99th percentile luminance of the image.
    texture: Option<(TextureHandle, [f32; 2])>,
    loading: Option<Receiver<Decoded>>,
    picker: Option<Receiver<Option<String>>>,
}

enum Resolved<'a> {
    None,
    Scene(Scene),
    Image(&'a TextureHandle, [f32; 2]),
}

impl Backdrop {
    /// Finishes picker and decode jobs and starts a decode when the path changed.
    /// Returns a message for a toast when the image cannot be used.
    pub fn sync(&mut self, ctx: &egui::Context, settings: &mut Settings) -> Option<String> {
        if let Some(choice) = self.picker.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.picker = None;
            if let Some(path) = choice {
                settings.bg_image = path;
            }
        }
        if self.key != settings.bg_image {
            self.key = settings.bg_image.clone();
            self.texture = None;
            self.loading = match source(settings) {
                Source::File(path) => Some(spawn_decode(ctx.clone(), path)),
                _ => None,
            };
        }
        let decoded = self.loading.as_ref()?.try_recv().ok()?;
        self.loading = None;
        match decoded {
            Ok((image, lum)) => {
                let texture = ctx.load_texture("glint-background", image, TextureOptions::LINEAR);
                self.texture = Some((texture, lum));
                None
            }
            Err(e) => Some(format!("Background image unavailable, using the default: {e}")),
        }
    }

    pub fn choose(&mut self, ctx: &egui::Context) {
        if self.picker.is_none() {
            let (tx, rx) = mpsc::channel();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(pick_file());
                ctx.request_repaint();
            });
            self.picker = Some(rx);
        }
    }

    pub fn picking(&self) -> bool {
        self.picker.is_some()
    }

    fn resolved(&self, settings: &Settings) -> Resolved<'_> {
        match source(settings) {
            Source::None => Resolved::None,
            Source::Scene(scene) => Resolved::Scene(scene),
            // Still loading or failed: show the default scene meanwhile.
            Source::File(_) => match &self.texture {
                Some((texture, lum)) => Resolved::Image(texture, *lum),
                None => Resolved::Scene(auto_scene(settings)),
            },
        }
    }

    /// Scrim strength actually used: the user's dim, raised when needed to keep text AA.
    pub fn scrim(&self, settings: &Settings) -> f32 {
        let (lo, hi) = match self.resolved(settings) {
            Resolved::None => return 0.0,
            Resolved::Scene(scene) => scene
                .fills()
                .iter()
                .map(|c| theme::luminance(*c))
                .fold((1.0f32, 0.0f32), |(lo, hi), l| (lo.min(l), hi.max(l))),
            Resolved::Image(_, lum) => (lum[0], lum[1]),
        };
        let worst = if settings.dark { hi } else { lo };
        settings.bg_dim.max(theme::scrim_floor(settings.dark, worst))
    }

    /// Paints the background and its scrim; call first, before any panel.
    pub fn paint(&self, painter: &Painter, rect: Rect, settings: &Settings) {
        let ink = theme::Palette::new(settings.dark, 0).ink;
        match self.resolved(settings) {
            Resolved::None => return,
            Resolved::Scene(Scene::Sky) => sky(painter, rect, ink),
            Resolved::Scene(Scene::Night) => night(painter, rect, ink),
            Resolved::Scene(Scene::Candy) => candy(painter, rect, ink),
            Resolved::Image(texture, _) => {
                // Cover-fit, centred.
                let size = texture.size_vec2();
                let scale = (rect.width() / size.x).max(rect.height() / size.y);
                let uv = Rect::from_center_size(
                    pos2(0.5, 0.5),
                    vec2(rect.width() / (size.x * scale), rect.height() / (size.y * scale)),
                );
                painter.image(texture.id(), rect, uv, Color32::WHITE);
            }
        }
        let strength = (self.scrim(settings) * 255.0).round() as u8;
        painter.rect_filled(rect, 0.0, theme::alpha(theme::scrim_color(settings.dark), strength));
    }
}

fn spawn_decode(ctx: egui::Context, path: PathBuf) -> Receiver<Decoded> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(decode(&path));
        ctx.request_repaint();
    });
    rx
}

fn decode(path: &Path) -> Decoded {
    let fail = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let bytes = std::fs::read(path).map_err(|e| fail(&e))?;
    let mut img = image::load_from_memory(&bytes).map_err(|e| fail(&e))?;
    if img.width().max(img.height()) > MAX_SIDE {
        img = img.resize(MAX_SIDE, MAX_SIDE, image::imageops::FilterType::Triangle);
    }
    let rgba = img.to_rgba8();
    // 1st/99th percentile, so a few stray pixels do not force a heavy scrim.
    let mut lums: Vec<f32> = rgba
        .pixels()
        .step_by(7)
        .map(|px| theme::luminance(Color32::from_rgb(px[0], px[1], px[2])))
        .collect();
    lums.sort_by(f32::total_cmp);
    let at = |q: f32| lums.get(((lums.len().max(1) - 1) as f32 * q) as usize).copied();
    let lum = [at(0.01).unwrap_or(0.0), at(0.99).unwrap_or(1.0)];
    let size = [rgba.width() as usize, rgba.height() as usize];
    Ok((ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()), lum))
}

#[cfg(target_os = "windows")]
fn pick_file() -> Option<String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let script = "Add-Type -AssemblyName System.Windows.Forms; \
        [Console]::OutputEncoding = [Text.Encoding]::UTF8; \
        $owner = New-Object System.Windows.Forms.Form -Property @{ TopMost = $true }; \
        $d = New-Object System.Windows.Forms.OpenFileDialog; \
        $d.Title = 'Choose background image'; \
        $d.Filter = 'Images (*.png;*.jpg;*.jpeg;*.webp)|*.png;*.jpg;*.jpeg;*.webp'; \
        if ($d.ShowDialog($owner) -eq [System.Windows.Forms.DialogResult]::OK) { [Console]::Out.Write($d.FileName) }";
    let out = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-STA", "-WindowStyle", "Hidden", "-Command", script])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!path.is_empty()).then_some(path)
}

#[cfg(not(target_os = "windows"))]
fn pick_file() -> Option<String> {
    let out = Command::new("zenity")
        .args(["--file-selection", "--title=Choose background image", "--file-filter=Images | *.png *.jpg *.jpeg *.webp"])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!path.is_empty()).then_some(path)
}

fn gradient(painter: &Painter, rect: Rect, top: Color32, bottom: Color32) {
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), top);
    mesh.colored_vertex(rect.right_bottom(), bottom);
    mesh.colored_vertex(rect.left_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(Shape::mesh(mesh));
}

/// Overlapping circles with one shared ink outline (outlines first, fills on top).
fn puff(painter: &Painter, circles: &[(Pos2, f32)], fill: Color32, ink: Color32, width: f32) {
    for (c, r) in circles {
        painter.circle_filled(*c, r + width, ink);
    }
    for (c, r) in circles {
        painter.circle_filled(*c, *r, fill);
    }
}

fn cloud(painter: &Painter, at: Pos2, u: f32, ink: Color32) {
    let parts = [(-1.3, 0.35, 0.75), (-0.45, -0.1, 1.0), (0.6, 0.0, 0.9), (1.4, 0.4, 0.65), (0.1, 0.5, 0.8)];
    let circles: Vec<(Pos2, f32)> = parts.iter().map(|&(x, y, r)| (at + vec2(x, y) * u, r * u)).collect();
    puff(painter, &circles, CLOUD, ink, 3.0);
}

fn hill(painter: &Painter, rect: Rect, x: f32, top: f32, radius: f32, fill: Color32, ink: Color32) {
    let center = pos2(rect.left() + x * rect.width(), rect.bottom() - top * rect.height() + radius);
    painter.circle(center, radius, fill, Stroke::new(3.0, ink));
}

fn sky(painter: &Painter, rect: Rect, ink: Color32) {
    let (w, h) = (rect.width(), rect.height());
    let at = |x: f32, y: f32| pos2(rect.left() + x * w, rect.top() + y * h);
    gradient(painter, rect, SKY_TOP, SKY_BOTTOM);
    painter.circle(at(0.86, 0.2), h * 0.08, SUN, Stroke::new(3.0, ink));
    let u = h * 0.05;
    cloud(painter, at(0.2, 0.2), u, ink);
    cloud(painter, at(0.56, 0.12), u * 0.8, ink);
    cloud(painter, at(0.74, 0.42), u * 1.1, ink);
    hill(painter, rect, 0.22, 0.36, w * 0.7, HILL_BACK, ink);
    hill(painter, rect, 0.86, 0.26, w * 0.55, HILL_FRONT, ink);
}

fn night(painter: &Painter, rect: Rect, ink: Color32) {
    let (w, h) = (rect.width(), rect.height());
    let at = |x: f32, y: f32| pos2(rect.left() + x * w, rect.top() + y * h);
    gradient(painter, rect, NIGHT_TOP, NIGHT_BOTTOM);
    // Fixed pseudo-random stars so the sky does not flicker between frames.
    let mut seed: u32 = 0x9E37_79B9;
    let mut next = || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) as f32 / (1u32 << 24) as f32
    };
    for i in 0..90 {
        let p = at(next(), next() * 0.75);
        let r = 0.8 + next() * 1.6;
        if i % 15 == 0 {
            sparkle(painter, p, r * 4.0, ink);
        } else {
            painter.circle_filled(p, r, STAR);
        }
    }
    let moon = at(0.82, 0.22);
    let r = h * 0.06;
    painter.circle(moon, r, MOON, Stroke::new(3.0, ink));
    for (dx, dy, cr) in [(-0.3, -0.2, 0.18), (0.25, 0.25, 0.13), (0.3, -0.35, 0.09)] {
        painter.circle_filled(moon + vec2(dx, dy) * r, cr * r, theme::alpha(NIGHT_TOP, 40));
    }
    hill(painter, rect, 0.25, 0.3, w * 0.7, NIGHT_HILL, ink);
    hill(painter, rect, 0.9, 0.22, w * 0.5, NIGHT_TOP, ink);
}

fn sparkle(painter: &Painter, c: Pos2, r: f32, ink: Color32) {
    let pts = [c + vec2(0.0, -r), c + vec2(r * 0.25, 0.0), c + vec2(0.0, r), c + vec2(-r * 0.25, 0.0)];
    painter.add(Shape::convex_polygon(pts.to_vec(), SUN, Stroke::new(1.0, ink)));
    let pts = [c + vec2(-r, 0.0), c + vec2(0.0, -r * 0.25), c + vec2(r, 0.0), c + vec2(0.0, r * 0.25)];
    painter.add(Shape::convex_polygon(pts.to_vec(), SUN, Stroke::new(1.0, ink)));
}

fn candy(painter: &Painter, rect: Rect, ink: Color32) {
    let (w, h) = (rect.width(), rect.height());
    let at = |x: f32, y: f32| pos2(rect.left() + x * w, rect.top() + y * h);
    gradient(painter, rect, CANDY_TOP, CANDY_BOTTOM);
    let step = h * 0.06;
    let mut row = 0;
    let mut y = rect.top() + step / 2.0;
    while y < rect.bottom() {
        let mut x = rect.left() + if row % 2 == 0 { step / 2.0 } else { step };
        while x < rect.right() {
            painter.circle_filled(pos2(x, y), step * 0.12, theme::alpha(CLOUD, 170));
            x += step;
        }
        y += step;
        row += 1;
    }
    let blobs = [(0.1, 0.18, 0.2), (0.42, 0.85, 0.24), (0.74, 0.16, 0.17), (0.95, 0.7, 0.22), (0.3, 0.45, 0.1)];
    for (i, (x, y, r)) in blobs.into_iter().enumerate() {
        painter.circle(at(x, y), r * h, BLOBS[i], Stroke::new(3.0, ink));
    }
}
