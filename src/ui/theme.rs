use std::sync::Arc;

use eframe::egui::{
    self, vec2, Color32, CornerRadius, FontFamily, FontId, Frame, Margin, Painter, Pos2, Rect,
    Shadow, Shape, Stroke, StrokeKind, Style, TextStyle, Vec2, Visuals,
};
use eframe::egui::style::WidgetVisuals;

use super::config::Settings;

pub struct Accent {
    pub name: &'static str,
    pub color: Color32,
}

// Candy accents; each keeps ink text above WCAG AA (Grape is lifted from #9B5DE5 for that).
pub const ACCENTS: [Accent; 6] = [
    Accent { name: "Sky", color: Color32::from_rgb(0x4D, 0x96, 0xFF) },
    Accent { name: "Mint", color: Color32::from_rgb(0x3D, 0xDC, 0x97) },
    Accent { name: "Grape", color: Color32::from_rgb(0xA7, 0x7B, 0xEB) },
    Accent { name: "Bubblegum", color: Color32::from_rgb(0xFF, 0x6B, 0x9D) },
    Accent { name: "Sunny", color: Color32::from_rgb(0xFF, 0xC9, 0x3C) },
    Accent { name: "Tangerine", color: Color32::from_rgb(0xFF, 0x8C, 0x42) },
];

/// Outline width for cards, buttons, inputs and pills.
pub const OUTLINE: f32 = 2.5;
/// Hard shadow offset at rest.
pub const DEPTH: f32 = 4.0;
const INK: Color32 = Color32::from_rgb(0x1B, 0x1B, 0x2F);
const SUNNY: Color32 = Color32::from_rgb(0xFF, 0xC9, 0x3C);
const SHELL: Color32 = Color32::from_rgb(0xFF, 0x6B, 0x4A);

#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub bg: Color32,
    pub sidebar: Color32,
    pub panel: Color32,
    pub card: Color32,
    pub field: Color32,
    pub hover: Color32,
    pub border: Color32,
    /// Outline and hard-shadow colour.
    pub ink: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub faint: Color32,
    pub accent: Color32,
    /// Accent shade that passes AA as text or icon on cards.
    pub accent_text: Color32,
    pub accent_soft: Color32,
    /// Status colours safe for text; the `*_fill` variants are candy fills for pills and banners.
    pub success: Color32,
    pub warning: Color32,
    pub danger: Color32,
    pub success_fill: Color32,
    pub warning_fill: Color32,
    pub danger_fill: Color32,
    pub idle_fill: Color32,
    pub on_accent: Color32,
}

impl Palette {
    /// Palette for the current settings: glass (translucent) surfaces unless the background is "none".
    pub fn from_settings(s: &Settings) -> Self {
        let mut p = Self::new(s.dark, s.accent);
        if s.bg_image != "none" {
            let op = s.bg_opacity.clamp(0.8, 1.0);
            let a = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            p.bg = Color32::TRANSPARENT;
            p.card = alpha(p.card, a(op));
            p.sidebar = alpha(p.sidebar, a(op - 0.14));
            p.field = alpha(p.field, a(op + 0.07));
            // Page-level text sits on the scrim alone, and the scrim floor is computed for `muted`.
            p.faint = p.muted;
        }
        p
    }

    pub fn new(dark: bool, accent_index: usize) -> Self {
        let accent = ACCENTS
            .get(accent_index)
            .map(|a| a.color)
            .unwrap_or(ACCENTS[0].color);
        let mint = Color32::from_rgb(0x3D, 0xDC, 0x97);
        let red = Color32::from_rgb(0xFF, 0x5C, 0x5C);
        if dark {
            let cream = Color32::from_rgb(0xFF, 0xF6, 0xE5);
            let ink = Color32::from_rgb(0x0B, 0x0A, 0x12);
            Self {
                dark,
                bg: Color32::from_rgb(0x1E, 0x1B, 0x2E),
                sidebar: Color32::from_rgb(0x27, 0x24, 0x3C),
                panel: Color32::from_rgb(0x2D, 0x2A, 0x45),
                card: Color32::from_rgb(0x2D, 0x2A, 0x45),
                field: Color32::from_rgb(0x23, 0x20, 0x38),
                hover: Color32::from_rgb(0x3B, 0x37, 0x5A),
                border: Color32::from_rgb(0x45, 0x40, 0x66),
                ink,
                text: cream,
                muted: Color32::from_rgb(0xCF, 0xC8, 0xE6),
                faint: Color32::from_rgb(0xA9, 0xA3, 0xC6),
                accent,
                accent_text: mix(accent, cream, 0.25),
                accent_soft: alpha(accent, 40),
                success: mint,
                warning: SUNNY,
                danger: Color32::from_rgb(0xFF, 0x8A, 0x8A),
                success_fill: mint,
                warning_fill: SUNNY,
                danger_fill: red,
                idle_fill: Color32::from_rgb(0x8C, 0x87, 0xA6),
                on_accent: INK,
            }
        } else {
            Self {
                dark,
                bg: Color32::from_rgb(0xFF, 0xF6, 0xE5),
                sidebar: Color32::from_rgb(0xFF, 0xE7, 0xAE),
                panel: Color32::WHITE,
                card: Color32::WHITE,
                field: Color32::from_rgb(0xFF, 0xFD, 0xF7),
                hover: Color32::from_rgb(0xFF, 0xF0, 0xCC),
                border: Color32::from_rgb(0xE6, 0xD8, 0xBC),
                ink: INK,
                text: INK,
                muted: Color32::from_rgb(0x5B, 0x58, 0x73),
                faint: Color32::from_rgb(0x6E, 0x6A, 0x86),
                accent,
                accent_text: mix(accent, INK, 0.55),
                accent_soft: alpha(accent, 50),
                success: Color32::from_rgb(0x13, 0x79, 0x5B),
                warning: Color32::from_rgb(0x8F, 0x5B, 0x00),
                danger: Color32::from_rgb(0xB0, 0x1E, 0x1E),
                success_fill: mint,
                warning_fill: SUNNY,
                danger_fill: red,
                idle_fill: Color32::from_rgb(0xDA, 0xD6, 0xE5),
                on_accent: INK,
            }
        }
    }

    pub fn outline(&self) -> Stroke {
        Stroke::new(OUTLINE, self.ink)
    }

    pub fn shadow(&self, depth: i8) -> Shadow {
        Shadow { offset: [depth, depth], blur: 0, spread: 0, color: self.ink }
    }

    /// Card with ink outline and hard offset shadow.
    pub fn card_frame(&self) -> Frame {
        Frame::new()
            .fill(self.card)
            .stroke(self.outline())
            .corner_radius(14)
    }

    /// Tinted message strip (errors, warnings) in the same outlined style.
    pub fn banner(&self, tint: Color32) -> Frame {
        // The card colour leaning towards the tint, at the card's opacity: a bare translucent
        // tint let the backdrop show through and made the message hard to read.
        let [r, g, b, a] = self.card.to_srgba_unmultiplied();
        Frame::new()
            .fill(alpha(mix(Color32::from_rgb(r, g, b), tint, 0.22), a))
            .stroke(self.outline())
            .corner_radius(10)
            .inner_margin(10)
    }
}

/// Shows a frame with its hard shadow painted only outside the frame, so translucent (glass)
/// fills never let the shadow show through.
pub trait Glass {
    fn show_glass<R>(self, ui: &mut egui::Ui, p: &Palette, add: impl FnOnce(&mut egui::Ui) -> R) -> egui::InnerResponse<R>;
}

impl Glass for Frame {
    fn show_glass<R>(self, ui: &mut egui::Ui, p: &Palette, add: impl FnOnce(&mut egui::Ui) -> R) -> egui::InnerResponse<R> {
        let radius = self.corner_radius;
        let response = self.show(ui, add);
        let rect = response.response.rect;
        hard_shadow(ui.painter(), rect, rect.translate(Vec2::splat(DEPTH)), radius, p.ink);
        response
    }
}

/// Paints `shadow` (a rounded rect) only where it sticks out to the right of and below `face`.
fn hard_shadow(painter: &Painter, face: Rect, shadow: Rect, radius: CornerRadius, color: Color32) {
    let right = Rect::from_min_max(Pos2::new(face.right(), shadow.top()), shadow.max);
    let below = Rect::from_min_max(Pos2::new(shadow.left(), face.bottom()), shadow.max);
    for strip in [right, below] {
        let clip = strip.intersect(painter.clip_rect());
        if clip.is_positive() {
            painter.with_clip_rect(clip).rect_filled(shadow, radius, color);
        }
    }
}

/// Paints a chunky block: ink shadow, fill and outline. Hover lifts it, press pushes it into
/// the shadow. Returns the face rect so the content moves with it.
pub fn block(painter: &Painter, rect: Rect, radius: u8, fill: Color32, p: &Palette, hovered: bool, pressed: bool) -> Rect {
    let lift = if pressed { DEPTH - 1.5 } else if hovered { -1.0 } else { 0.0 };
    let face = rect.translate(Vec2::splat(lift));
    let corner = CornerRadius::same(radius);
    hard_shadow(painter, face, rect.translate(Vec2::splat(DEPTH)), corner, p.ink);
    painter.rect(face, corner, fill, p.outline(), StrokeKind::Inside);
    face
}

/// The glint crab (assets/logo.svg drawn with the painter; same 256-unit geometry),
/// centred on `center` inside a `size` square.
pub fn mascot(painter: &Painter, center: Pos2, size: f32, ink: Color32) {
    let k = size / 256.0;
    let at = |x: f32, y: f32| center + vec2(x - 128.0, y - 128.0) * k;
    let w = |units: f32| (units * k).max(1.0);
    let seg = |a: Pos2, b: Pos2, width: f32, color: Color32| {
        painter.line_segment([a, b], Stroke::new(width, color));
        painter.circle_filled(a, width / 2.0, color);
        painter.circle_filled(b, width / 2.0, color);
    };
    let legs = [(70.0, 186.0, 40.0, 210.0), (84.0, 198.0, 60.0, 230.0), (100.0, 208.0, 88.0, 240.0)];
    for (width, color) in [(w(18.0), ink), (w(8.0), SHELL)] {
        for (x1, y1, x2, y2) in legs {
            seg(at(x1, y1), at(x2, y2), width, color);
            seg(at(256.0 - x1, y1), at(256.0 - x2, y2), width, color);
        }
    }
    for (width, color) in [(w(20.0), ink), (w(10.0), SHELL)] {
        seg(at(70.0, 158.0), at(46.0, 106.0), width, color);
        seg(at(186.0, 158.0), at(210.0, 106.0), width, color);
    }
    let line = Stroke::new(w(8.0), ink);
    painter.add(Shape::ellipse_filled(at(136.0, 176.0), vec2(78.0, 50.0) * k, ink));
    painter.add(Shape::ellipse_filled(at(128.0, 168.0), vec2(78.0, 50.0) * k, SHELL));
    painter.add(Shape::ellipse_stroke(at(128.0, 168.0), vec2(78.0, 50.0) * k, line));
    seg(at(110.0, 124.0), at(102.0, 88.0), w(9.0), ink);
    seg(at(146.0, 124.0), at(154.0, 88.0), w(9.0), ink);
    for x in [102.0, 154.0] {
        painter.circle(at(x, 78.0), 18.0 * k, Color32::WHITE, Stroke::new(w(7.0), ink));
        painter.circle_filled(at(x + 5.0, 75.0), 8.0 * k, ink);
        painter.circle_filled(at(x + 2.0, 72.0), 3.0 * k, Color32::WHITE);
    }
    for x in [94.0, 162.0] {
        painter.circle_filled(at(x, 178.0), 9.0 * k, Color32::from_rgb(0xFF, 0x9E, 0xBB));
    }
    let smile: Vec<Pos2> = (0..=10)
        .map(|i| {
            let t = (20.0 + 14.0 * i as f32).to_radians();
            at(128.0 + 20.0 * t.cos(), 168.0 + 20.0 * t.sin())
        })
        .collect();
    painter.add(Shape::line(smile, Stroke::new(w(7.0), ink)));
    for x in [44.0, 212.0] {
        painter.circle(at(x, 90.0), 25.0 * k, SHELL, line);
    }
    seg(at(44.0, 90.0), at(26.0, 70.0), w(7.0), ink);
    seg(at(212.0, 90.0), at(230.0, 70.0), w(7.0), ink);
    // Four-point glint sparkle: filled as triangles from its centre (it is not convex), then outlined.
    let star: Vec<Pos2> = [(222.0, 6.0), (230.0, 34.0), (252.0, 42.0), (230.0, 50.0), (222.0, 74.0), (214.0, 50.0), (192.0, 42.0), (214.0, 34.0)]
        .iter()
        .map(|&(x, y)| at(x, y))
        .collect();
    let mid = at(222.0, 42.0);
    for i in 0..star.len() {
        painter.add(Shape::convex_polygon(vec![mid, star[i], star[(i + 1) % star.len()]], SUNNY, Stroke::NONE));
    }
    painter.add(Shape::closed_line(star, Stroke::new(w(7.0), ink)));
}

/// Thick accent ring (with an ink contour) around whichever widget has keyboard focus.
pub fn focus_ring(ctx: &egui::Context, p: &Palette) {
    let Some(response) = ctx.memory(|m| m.focused()).and_then(|id| ctx.read_response(id)) else {
        return;
    };
    let rect = response.interact_rect.expand(3.0);
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("glint-focus")));
    painter.rect_stroke(rect, CornerRadius::same(12), Stroke::new(3.0, p.accent), StrokeKind::Outside);
    painter.rect_stroke(rect.expand(3.0), CornerRadius::same(14), Stroke::new(1.5, p.ink), StrokeKind::Outside);
}

/// Bold weight of the bundled rounded font.
pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

/// Nunito (SIL OFL, see assets/fonts/OFL.txt) first; egui's defaults stay as fallback for icons and emoji.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "nunito".into(),
        Arc::new(egui::FontData::from_static(include_bytes!("../../assets/fonts/Nunito-Regular.ttf"))),
    );
    fonts.font_data.insert(
        "nunito-bold".into(),
        Arc::new(egui::FontData::from_static(include_bytes!("../../assets/fonts/Nunito-Bold.ttf"))),
    );
    let proportional = fonts.families.entry(FontFamily::Proportional).or_default();
    let mut bold = proportional.clone();
    proportional.insert(0, "nunito".into());
    bold.insert(0, "nunito-bold".into());
    fonts.families.insert(FontFamily::Name("bold".into()), bold);
    ctx.set_fonts(fonts);
}

pub fn apply(ctx: &egui::Context, settings: &Settings) {
    let palette = Palette::from_settings(settings);
    let theme = if settings.dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    };
    ctx.set_theme(theme);

    let mut style = Style::default();
    style.visuals = visuals(&palette);
    style.spacing.item_spacing = Vec2::new(9.0, 8.0);
    style.spacing.button_padding = Vec2::new(12.0, 6.0);
    style.spacing.interact_size = Vec2::new(30.0, 30.0);
    style.spacing.menu_margin = Margin::same(8);
    style.spacing.indent = 18.0;
    style.spacing.slider_width = 170.0;
    style.animation_time = 0.08;

    let s = settings.font_scale;
    style.text_styles.insert(TextStyle::Small, FontId::proportional(11.5 * s));
    style.text_styles.insert(TextStyle::Body, FontId::proportional(14.0 * s));
    style.text_styles.insert(TextStyle::Button, FontId::proportional(13.5 * s));
    style.text_styles.insert(TextStyle::Heading, bold(22.0 * s));
    style.text_styles.insert(TextStyle::Monospace, FontId::monospace(12.0 * s));

    ctx.set_style_of(theme, style);
}

fn visuals(p: &Palette) -> Visuals {
    let mut v = if p.dark { Visuals::dark() } else { Visuals::light() };
    v.dark_mode = p.dark;
    v.panel_fill = p.bg;
    v.window_fill = p.panel;
    v.window_stroke = p.outline();
    v.window_shadow = p.shadow(DEPTH as i8);
    v.popup_shadow = p.shadow(3);
    v.window_corner_radius = CornerRadius::same(14);
    v.menu_corner_radius = CornerRadius::same(10);
    v.faint_bg_color = p.hover;
    v.extreme_bg_color = p.field;
    v.hyperlink_color = p.accent_text;
    // Selected items get a solid accent with ink text, so every candy accent stays readable.
    v.selection.bg_fill = p.accent;
    v.selection.stroke = Stroke::new(2.0, p.on_accent);

    let radius = CornerRadius::same(10);
    let widget = |fill: Color32, stroke: Stroke, fg: Color32, expansion: f32| WidgetVisuals {
        bg_fill: fill,
        weak_bg_fill: fill,
        bg_stroke: stroke,
        corner_radius: radius,
        fg_stroke: Stroke::new(1.8, fg),
        expansion,
    };
    v.widgets.noninteractive = WidgetVisuals {
        bg_fill: Color32::TRANSPARENT,
        weak_bg_fill: Color32::TRANSPARENT,
        bg_stroke: Stroke::new(2.0, p.border),
        corner_radius: radius,
        fg_stroke: Stroke::new(1.0, p.text),
        expansion: 0.0,
    };
    // bg_fill is the slider rail and checkbox well; it needs to show on white cards.
    v.widgets.inactive = WidgetVisuals {
        weak_bg_fill: p.card,
        ..widget(p.border, Stroke::new(2.0, p.ink), p.text, 0.0)
    };
    v.slider_trailing_fill = true;
    v.widgets.hovered = widget(p.hover, p.outline(), p.text, 1.0);
    v.widgets.active = widget(p.accent, p.outline(), p.on_accent, 1.0);
    v.widgets.open = widget(p.hover, p.outline(), p.text, 0.0);
    v
}

pub fn alpha(color: Color32, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), a)
}

/// Linear blend from `a` towards `b` by `t` (0..=1).
fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let lerp = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(lerp(a.r(), b.r()), lerp(a.g(), b.g()), lerp(a.b(), b.b()))
}

/// WCAG relative luminance.
pub fn luminance(c: Color32) -> f32 {
    let lin = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
}

/// WCAG contrast ratio.
pub fn contrast(a: Color32, b: Color32) -> f32 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// Colour laid over background images: cream in light mode, plum in dark mode.
pub fn scrim_color(dark: bool) -> Color32 {
    Palette::new(dark, 0).bg
}

/// Smallest scrim strength (0..=1) that keeps `muted` text AA over a backdrop whose
/// worst-case luminance is `worst` (darkest in light mode, brightest in dark mode).
pub fn scrim_floor(dark: bool, worst: f32) -> f32 {
    let muted = Palette::new(dark, 0).muted;
    let v = if worst <= 0.003_130_8 { worst * 12.92 } else { 1.055 * worst.powf(1.0 / 2.4) - 0.055 };
    let grey = (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let grey = Color32::from_rgb(grey, grey, grey);
    (0..=40)
        .map(|i| i as f32 / 40.0)
        .find(|&s| contrast(muted, mix(grey, scrim_color(dark), s)) >= 4.6)
        .unwrap_or(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrim_floor_keeps_muted_text_aa() {
        for dark in [false, true] {
            let muted = Palette::new(dark, 0).muted;
            for step in 0..=20 {
                let worst = step as f32 / 20.0;
                let s = scrim_floor(dark, worst);
                for grey in [0u8, 64, 128, 192, 255] {
                    let g = Color32::from_rgb(grey, grey, grey);
                    let past_worst = if dark { luminance(g) > worst } else { luminance(g) < worst };
                    if !past_worst {
                        assert!(contrast(muted, mix(g, scrim_color(dark), s)) >= 4.5, "dark={dark} worst={worst} grey={grey}");
                    }
                }
            }
        }
    }

    #[test]
    fn text_colours_pass_aa() {
        for dark in [false, true] {
            for i in 0..ACCENTS.len() {
                let p = Palette::new(dark, i);
                for bg in [p.card, p.bg] {
                    for fg in [p.text, p.muted, p.faint, p.accent_text, p.success, p.warning, p.danger] {
                        assert!(contrast(fg, bg) >= 4.5, "dark={dark} accent={i} {fg:?} on {bg:?}");
                    }
                }
                for fill in [p.accent, p.success_fill, p.warning_fill, p.danger_fill, p.idle_fill] {
                    assert!(contrast(p.on_accent, fill) >= 4.5, "ink on {fill:?}");
                }
            }
        }
    }
}
