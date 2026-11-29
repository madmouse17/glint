use eframe::egui::{
    self, Color32, CornerRadius, FontId, Margin, Stroke, Style, TextStyle, Vec2, Visuals,
};
use eframe::egui::style::WidgetVisuals;

use super::config::Settings;

pub struct Accent {
    pub name: &'static str,
    pub color: Color32,
}

pub const ACCENTS: [Accent; 6] = [
    Accent { name: "Blue", color: Color32::from_rgb(64, 158, 255) },
    Accent { name: "Teal", color: Color32::from_rgb(20, 184, 166) },
    Accent { name: "Violet", color: Color32::from_rgb(139, 92, 246) },
    Accent { name: "Rose", color: Color32::from_rgb(244, 63, 94) },
    Accent { name: "Amber", color: Color32::from_rgb(245, 158, 11) },
    Accent { name: "Green", color: Color32::from_rgb(34, 197, 94) },
];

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
    pub border_strong: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub faint: Color32,
    pub accent: Color32,
    pub accent_soft: Color32,
    pub accent_line: Color32,
    pub success: Color32,
    pub warning: Color32,
    pub danger: Color32,
    pub on_accent: Color32,
}

impl Palette {
    pub fn new(dark: bool, accent_index: usize) -> Self {
        let accent = ACCENTS
            .get(accent_index)
            .map(|a| a.color)
            .unwrap_or(ACCENTS[0].color);
        if dark {
            Self {
                dark,
                bg: Color32::from_rgb(29, 32, 51),
                sidebar: Color32::from_rgb(40, 43, 61),
                panel: Color32::from_rgb(36, 39, 57),
                card: Color32::from_rgb(39, 43, 62),
                field: Color32::from_rgb(25, 28, 44),
                hover: Color32::from_rgb(50, 54, 74),
                border: Color32::from_rgb(54, 59, 82),
                border_strong: Color32::from_rgb(71, 75, 96),
                text: Color32::from_rgb(231, 233, 242),
                muted: Color32::from_rgb(141, 147, 170),
                faint: Color32::from_rgb(105, 111, 135),
                accent,
                accent_soft: alpha(accent, 34),
                accent_line: alpha(accent, 150),
                success: Color32::from_rgb(52, 211, 153),
                warning: Color32::from_rgb(251, 191, 36),
                danger: Color32::from_rgb(251, 113, 133),
                on_accent: Color32::from_rgb(255, 255, 255),
            }
        } else {
            Self {
                dark,
                bg: Color32::from_rgb(244, 246, 251),
                sidebar: Color32::from_rgb(255, 255, 255),
                panel: Color32::from_rgb(255, 255, 255),
                card: Color32::from_rgb(255, 255, 255),
                field: Color32::from_rgb(247, 249, 252),
                hover: Color32::from_rgb(238, 242, 248),
                border: Color32::from_rgb(226, 231, 240),
                border_strong: Color32::from_rgb(207, 214, 228),
                text: Color32::from_rgb(29, 35, 51),
                muted: Color32::from_rgb(102, 112, 133),
                faint: Color32::from_rgb(152, 162, 179),
                accent,
                accent_soft: alpha(accent, 28),
                accent_line: alpha(accent, 130),
                success: Color32::from_rgb(22, 163, 74),
                warning: Color32::from_rgb(217, 119, 6),
                danger: Color32::from_rgb(220, 38, 38),
                on_accent: Color32::from_rgb(255, 255, 255),
            }
        }
    }
}

pub fn apply(ctx: &egui::Context, settings: &Settings) {
    let palette = Palette::new(settings.dark, settings.accent);
    let theme = if settings.dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    };
    ctx.set_theme(theme);

    let mut style = Style::default();
    style.visuals = visuals(&palette);
    style.spacing.item_spacing = Vec2::new(9.0, 7.0);
    style.spacing.button_padding = Vec2::new(12.0, 6.0);
    style.spacing.interact_size = Vec2::new(30.0, 30.0);
    style.spacing.menu_margin = Margin::same(8);
    style.spacing.indent = 18.0;
    style.spacing.slider_width = 170.0;
    style.animation_time = 0.12;

    let s = settings.font_scale;
    style.text_styles.insert(TextStyle::Small, FontId::proportional(11.0 * s));
    style.text_styles.insert(TextStyle::Body, FontId::proportional(13.5 * s));
    style.text_styles.insert(TextStyle::Button, FontId::proportional(13.0 * s));
    style.text_styles.insert(TextStyle::Heading, FontId::proportional(21.0 * s));
    style.text_styles.insert(TextStyle::Monospace, FontId::monospace(12.0 * s));

    ctx.set_style_of(theme, style);
}

fn visuals(p: &Palette) -> Visuals {
    let mut v = if p.dark { Visuals::dark() } else { Visuals::light() };
    v.dark_mode = p.dark;
    v.panel_fill = p.bg;
    v.window_fill = p.panel;
    v.window_stroke = Stroke::new(1.0, p.border);
    v.faint_bg_color = p.hover;
    v.extreme_bg_color = p.field;
    v.hyperlink_color = p.accent;
    v.menu_corner_radius = CornerRadius::same(10);
    v.selection.bg_fill = p.accent_soft;
    v.selection.stroke = Stroke::new(1.0, p.accent);

    let radius = CornerRadius::same(8);
    v.widgets.noninteractive = WidgetVisuals {
        bg_fill: Color32::TRANSPARENT,
        weak_bg_fill: Color32::TRANSPARENT,
        bg_stroke: Stroke::new(1.0, p.border),
        corner_radius: radius,
        fg_stroke: Stroke::new(1.0, p.text),
        expansion: 0.0,
    };
    v.widgets.inactive = WidgetVisuals {
        bg_fill: p.field,
        weak_bg_fill: p.card,
        bg_stroke: Stroke::new(1.0, p.border),
        corner_radius: radius,
        fg_stroke: Stroke::new(1.0, p.text),
        expansion: 0.0,
    };
    v.widgets.hovered = WidgetVisuals {
        bg_fill: p.hover,
        weak_bg_fill: p.hover,
        bg_stroke: Stroke::new(1.0, p.border_strong),
        corner_radius: radius,
        fg_stroke: Stroke::new(1.0, p.text),
        expansion: 0.0,
    };
    v.widgets.active = WidgetVisuals {
        bg_fill: p.accent,
        weak_bg_fill: p.accent,
        bg_stroke: Stroke::new(1.0, p.accent),
        corner_radius: radius,
        fg_stroke: Stroke::new(1.0, p.on_accent),
        expansion: 0.0,
    };
    v.widgets.open = WidgetVisuals {
        bg_fill: p.accent_soft,
        weak_bg_fill: p.accent_soft,
        bg_stroke: Stroke::new(1.0, p.accent_line),
        corner_radius: radius,
        fg_stroke: Stroke::new(1.0, p.text),
        expansion: 0.0,
    };
    v
}

pub fn alpha(color: Color32, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), a)
}
