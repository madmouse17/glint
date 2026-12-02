#![allow(dead_code)]

use eframe::egui::{
    Color32, CornerRadius, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Dashboard,
    Folder,
    File,
    FileText,
    Code,
    Image,
    Video,
    Audio,
    Archive,
    Database,
    Link,
    Terminal,
    Settings,
    Wrench,
    Server,
    Search,
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    Refresh,
    Sun,
    Moon,
    ChevronRight,
    Home,
    Download,
    Desktop,
    Documents,
    Pictures,
    Music,
    Movies,
    Drive,
    Copy,
    External,
    Info,
    Close,
    Check,
    Eye,
    EyeOff,
    SortAsc,
    SortDesc,
    Lock,
    Cpu,
    HardDrive,
    Globe,
    Play,
    Layers,
    Plus,
    Trash,
    Send,
    Sidebar,
}

pub fn paint(painter: &Painter, rect: Rect, icon: Icon, color: Color32, width: f32) {
    let side = rect.width().min(rect.height());
    if side <= 1.0 {
        return;
    }
    let origin = rect.center() - Vec2::splat(side * 0.5);
    let pen = Pen {
        painter,
        origin,
        scale: side / 24.0,
        color,
        stroke: Stroke::new(width.max(1.0), color),
    };
    match icon {
        Icon::Dashboard => {
            pen.rrect(3.0, 3.0, 7.5, 7.5, 1.8);
            pen.rrect(13.5, 3.0, 7.5, 7.5, 1.8);
            pen.rrect(3.0, 13.5, 7.5, 7.5, 1.8);
            pen.rrect(13.5, 13.5, 7.5, 7.5, 1.8);
        }
        Icon::Folder => {
            pen.closed(&[
                (3.0, 7.0),
                (3.0, 19.0),
                (21.0, 19.0),
                (21.0, 9.5),
                (12.5, 9.5),
                (10.5, 7.0),
            ]);
            pen.line(3.0, 7.0, 10.5, 7.0);
        }
        Icon::File => pen.file(),
        Icon::FileText => {
            pen.file();
            pen.line(9.0, 12.0, 15.0, 12.0);
            pen.line(9.0, 15.5, 15.0, 15.5);
            pen.line(9.0, 19.0, 13.0, 19.0);
        }
        Icon::Code => {
            pen.polyline(&[(9.0, 6.5), (3.5, 12.0), (9.0, 17.5)]);
            pen.polyline(&[(15.0, 6.5), (20.5, 12.0), (15.0, 17.5)]);
            pen.line(13.5, 5.0, 10.5, 19.0);
        }
        Icon::Image | Icon::Pictures => {
            pen.rrect(3.0, 4.0, 18.0, 16.0, 2.5);
            pen.circle(8.5, 9.0, 1.8);
            pen.polyline(&[(4.5, 18.0), (10.0, 12.5), (14.0, 16.0), (16.5, 13.5), (20.0, 17.0)]);
        }
        Icon::Video => {
            pen.rrect(2.5, 5.0, 13.0, 14.0, 2.2);
            pen.closed(&[(15.5, 10.0), (21.0, 7.0), (21.0, 17.0), (15.5, 14.0)]);
        }
        Icon::Audio => {
            pen.closed(&[(3.5, 9.0), (7.5, 9.0), (12.0, 5.0), (12.0, 19.0), (7.5, 15.0), (3.5, 15.0)]);
            pen.arc(12.5, 12.0, 4.8, 5.5, -55.0, 55.0);
            pen.arc(12.5, 12.0, 8.0, 8.8, -48.0, 48.0);
        }
        Icon::Archive => {
            pen.rrect(3.0, 4.0, 18.0, 5.0, 1.5);
            pen.rrect(4.5, 9.0, 15.0, 11.0, 1.8);
            pen.line(10.0, 12.0, 14.0, 12.0);
        }
        Icon::Database => {
            pen.ellipse_arc(12.0, 6.0, 7.5, 2.6, 0.0, 360.0);
            pen.arc(12.0, 6.0, 7.5, 2.6, 0.0, 180.0);
            pen.line(4.5, 6.0, 4.5, 18.0);
            pen.line(19.5, 6.0, 19.5, 18.0);
            pen.arc(12.0, 18.0, 7.5, 2.6, 0.0, 180.0);
            pen.arc(12.0, 12.0, 7.5, 2.6, 0.0, 180.0);
        }
        Icon::Link => {
            pen.rotated_link(7.5, 12.0, -0.7);
            pen.rotated_link(16.5, 12.0, -0.7);
        }
        Icon::Terminal => {
            pen.rrect(2.5, 4.0, 19.0, 16.0, 2.5);
            pen.polyline(&[(7.0, 9.0), (10.5, 12.0), (7.0, 15.0)]);
            pen.line(12.5, 15.0, 17.0, 15.0);
        }
        Icon::Settings => {
            pen.circle(12.0, 12.0, 3.2);
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::TAU / 8.0;
                let (s, c) = a.sin_cos();
                pen.line(12.0 + c * 5.4, 12.0 + s * 5.4, 12.0 + c * 8.6, 12.0 + s * 8.6);
            }
        }
        Icon::Wrench => {
            pen.closed(&[
                (13.2, 10.8),
                (15.8, 4.4),
                (18.6, 2.8),
                (21.2, 5.4),
                (19.6, 8.2),
                (13.2, 10.8),
            ]);
            pen.line(13.6, 10.4, 4.0, 20.0);
            pen.circle(4.4, 19.6, 1.4);
        }
        Icon::Server => {
            pen.rrect(3.0, 4.0, 18.0, 6.5, 1.8);
            pen.rrect(3.0, 13.5, 18.0, 6.5, 1.8);
            pen.dot(7.0, 7.2, 1.1);
            pen.dot(7.0, 16.7, 1.1);
            pen.line(12.0, 7.2, 17.5, 7.2);
            pen.line(12.0, 16.7, 17.5, 16.7);
        }
        Icon::Search => {
            pen.circle(10.5, 10.5, 6.3);
            pen.line(15.2, 15.2, 20.5, 20.5);
        }
        Icon::ArrowLeft => {
            pen.line(19.5, 12.0, 4.5, 12.0);
            pen.polyline(&[(10.0, 5.5), (3.8, 12.0), (10.0, 18.5)]);
        }
        Icon::ArrowRight => {
            pen.line(4.5, 12.0, 19.5, 12.0);
            pen.polyline(&[(14.0, 5.5), (20.2, 12.0), (14.0, 18.5)]);
        }
        Icon::ArrowUp => {
            pen.line(12.0, 20.0, 12.0, 4.5);
            pen.polyline(&[(5.5, 10.5), (12.0, 4.0), (18.5, 10.5)]);
        }
        Icon::Refresh => {
            pen.arc(12.0, 12.0, 7.2, 7.2, -55.0, 235.0);
            pen.polyline(&[(17.0, 2.8), (17.8, 7.4), (13.2, 8.0)]);
        }
        Icon::Sun => {
            pen.circle(12.0, 12.0, 4.2);
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::TAU / 8.0;
                let (s, c) = a.sin_cos();
                pen.line(12.0 + c * 6.4, 12.0 + s * 6.4, 12.0 + c * 9.2, 12.0 + s * 9.2);
            }
        }
        Icon::Moon => {
            let mut points = pen.arc_points(11.5, 12.0, 8.4, 8.8, 55.0, 305.0);
            points.extend(pen.arc_points(14.8, 12.0, 6.9, 7.5, 305.0, 55.0));
            pen.polyline_closed(points);
        }
        Icon::ChevronRight => pen.polyline(&[(9.5, 5.5), (16.0, 12.0), (9.5, 18.5)]),
        Icon::Home => {
            pen.polyline(&[(3.0, 11.5), (12.0, 3.5), (21.0, 11.5)]);
            pen.polyline(&[(5.5, 10.0), (5.5, 20.0), (18.5, 20.0), (18.5, 10.0)]);
            pen.polyline(&[(10.0, 20.0), (10.0, 14.0), (14.0, 14.0), (14.0, 20.0)]);
        }
        Icon::Download => {
            pen.line(12.0, 3.5, 12.0, 15.0);
            pen.polyline(&[(6.5, 10.0), (12.0, 15.5), (17.5, 10.0)]);
            pen.polyline(&[(4.0, 16.0), (4.0, 20.0), (20.0, 20.0), (20.0, 16.0)]);
        }
        Icon::Desktop => {
            pen.rrect(2.5, 3.5, 19.0, 13.0, 2.0);
            pen.line(8.0, 20.5, 16.0, 20.5);
            pen.line(12.0, 16.5, 12.0, 20.5);
        }
        Icon::Documents => {
            pen.rrect(5.0, 2.5, 12.0, 16.0, 1.8);
            pen.polyline(&[(17.5, 6.0), (19.5, 8.0), (19.5, 21.5), (8.0, 21.5), (8.0, 19.0)]);
            pen.line(8.0, 7.5, 14.0, 7.5);
            pen.line(8.0, 11.0, 14.0, 11.0);
            pen.line(8.0, 14.5, 12.0, 14.5);
        }
        Icon::Music => {
            pen.line(9.0, 17.5, 9.0, 5.5);
            pen.line(18.0, 15.0, 18.0, 3.5);
            pen.polyline(&[(9.0, 5.5), (18.0, 3.5)]);
            pen.circle(6.5, 18.0, 2.8);
            pen.circle(15.5, 15.5, 2.8);
        }
        Icon::Movies => {
            pen.rrect(2.5, 9.0, 19.0, 11.5, 1.8);
            pen.polyline(&[(2.5, 9.0), (4.0, 4.0), (21.5, 4.0), (21.5, 9.0)]);
            pen.line(8.0, 4.0, 6.5, 9.0);
            pen.line(13.0, 4.0, 11.5, 9.0);
            pen.line(18.0, 4.0, 16.5, 9.0);
        }
        Icon::Drive => {
            pen.rrect(2.5, 6.0, 19.0, 12.0, 3.0);
            pen.line(2.5, 13.5, 21.5, 13.5);
            pen.dot(7.0, 16.0, 1.1);
            pen.line(12.0, 16.0, 17.0, 16.0);
        }
        Icon::Copy => {
            pen.rrect(3.0, 3.0, 12.0, 14.0, 2.0);
            pen.polyline(&[(8.0, 8.0), (20.5, 8.0), (20.5, 21.0), (8.0, 21.0)]);
        }
        Icon::External => {
            pen.polyline(&[(13.0, 4.0), (20.0, 4.0), (20.0, 11.0)]);
            pen.line(20.0, 4.0, 11.0, 13.0);
            pen.polyline(&[(17.0, 14.0), (17.0, 20.0), (4.0, 20.0), (4.0, 7.0), (10.0, 7.0)]);
        }
        Icon::Info => {
            pen.circle(12.0, 12.0, 9.0);
            pen.line(12.0, 11.0, 12.0, 17.0);
            pen.dot(12.0, 7.6, 1.15);
        }
        Icon::Close => {
            pen.line(5.5, 5.5, 18.5, 18.5);
            pen.line(18.5, 5.5, 5.5, 18.5);
        }
        Icon::Check => pen.polyline(&[(4.5, 12.5), (9.5, 17.5), (19.5, 6.5)]),
        Icon::Eye => {
            pen.quad(2.0, 12.0, 12.0, 3.5, 22.0, 12.0);
            pen.quad(22.0, 12.0, 12.0, 20.5, 2.0, 12.0);
            pen.circle(12.0, 12.0, 2.6);
        }
        Icon::EyeOff => {
            pen.quad(2.0, 12.0, 12.0, 5.0, 22.0, 12.0);
            pen.circle(12.0, 12.0, 2.6);
            pen.line(4.0, 4.0, 20.0, 20.0);
        }
        Icon::SortAsc => {
            pen.line(3.0, 6.0, 15.0, 6.0);
            pen.line(3.0, 12.0, 11.0, 12.0);
            pen.line(3.0, 18.0, 7.0, 18.0);
            pen.line(18.5, 19.0, 18.5, 5.0);
            pen.polyline(&[(15.0, 8.5), (18.5, 4.8), (22.0, 8.5)]);
        }
        Icon::SortDesc => {
            pen.line(3.0, 6.0, 7.0, 6.0);
            pen.line(3.0, 12.0, 11.0, 12.0);
            pen.line(3.0, 18.0, 15.0, 18.0);
            pen.line(18.5, 5.0, 18.5, 19.0);
            pen.polyline(&[(15.0, 15.5), (18.5, 19.2), (22.0, 15.5)]);
        }
        Icon::Sidebar => {
            pen.rrect(3.5, 5.0, 17.0, 14.0, 2.5);
            pen.line(9.5, 5.0, 9.5, 19.0);
        }
        Icon::Lock => {
            pen.rrect(4.0, 10.0, 16.0, 11.0, 2.5);
            pen.arc(12.0, 10.0, 5.2, 5.2, 180.0, 360.0);
            pen.line(7.0, 10.0, 7.0, 7.5);
            pen.line(17.0, 10.0, 17.0, 7.5);
            pen.dot(12.0, 15.5, 1.4);
        }
        Icon::Cpu => {
            pen.rrect(5.0, 5.0, 14.0, 14.0, 2.0);
            pen.rrect(8.5, 8.5, 7.0, 7.0, 1.0);
            for i in [8.0, 12.0, 16.0] {
                pen.line(i, 2.0, i, 5.0);
                pen.line(i, 19.0, i, 22.0);
                pen.line(2.0, i, 5.0, i);
                pen.line(19.0, i, 22.0, i);
            }
        }
        Icon::HardDrive => {
            pen.rrect(2.5, 4.0, 19.0, 16.0, 2.5);
            pen.circle(12.0, 12.0, 4.2);
            pen.dot(12.0, 12.0, 1.0);
            pen.line(17.5, 7.0, 19.5, 7.0);
        }
        Icon::Globe => {
            pen.circle(12.0, 12.0, 9.0);
            pen.ellipse_arc(12.0, 12.0, 4.2, 9.0, 0.0, 360.0);
            pen.line(3.0, 12.0, 21.0, 12.0);
        }
        Icon::Play => pen.polygon(&[(7.5, 4.5), (20.0, 12.0), (7.5, 19.5)]),
        Icon::Layers => {
            pen.polyline_closed(vec![
                pen.at(12.0, 3.0),
                pen.at(21.0, 8.0),
                pen.at(12.0, 13.0),
                pen.at(3.0, 8.0),
            ]);
            pen.polyline(&[(3.0, 12.0), (12.0, 17.0), (21.0, 12.0)]);
            pen.polyline(&[(3.0, 16.0), (12.0, 21.0), (21.0, 16.0)]);
        }
        Icon::Plus => {
            pen.line(12.0, 4.5, 12.0, 19.5);
            pen.line(4.5, 12.0, 19.5, 12.0);
        }
        Icon::Trash => {
            pen.line(4.0, 7.0, 20.0, 7.0);
            pen.line(9.0, 7.0, 9.0, 4.5);
            pen.line(15.0, 7.0, 15.0, 4.5);
            pen.line(9.0, 4.5, 15.0, 4.5);
            pen.polyline(&[(5.5, 7.0), (6.8, 20.0), (17.2, 20.0), (18.5, 7.0)]);
            pen.line(10.0, 11.0, 10.6, 16.5);
            pen.line(14.0, 11.0, 13.4, 16.5);
        }
        Icon::Send => {
            pen.polygon(&[(3.0, 11.0), (21.0, 4.0), (14.0, 21.0), (11.0, 13.0)]);
            pen.line(11.0, 13.0, 21.0, 4.0);
        }
    }
}

struct Pen<'a> {
    painter: &'a Painter,
    origin: Pos2,
    scale: f32,
    color: Color32,
    stroke: Stroke,
}

impl Pen<'_> {
    fn at(&self, x: f32, y: f32) -> Pos2 {
        self.origin + Vec2::new(x * self.scale, y * self.scale)
    }

    fn line(&self, x1: f32, y1: f32, x2: f32, y2: f32) {
        self.painter
            .line_segment([self.at(x1, y1), self.at(x2, y2)], self.stroke);
    }

    fn polyline(&self, points: &[(f32, f32)]) {
        let points: Vec<Pos2> = points.iter().map(|&(x, y)| self.at(x, y)).collect();
        self.painter.add(Shape::line(points, self.stroke));
    }

    fn polyline_closed(&self, points: Vec<Pos2>) {
        let mut points = points;
        if let Some(&first) = points.first() {
            points.push(first);
        }
        self.painter.add(Shape::line(points, self.stroke));
    }

    fn closed(&self, points: &[(f32, f32)]) {
        let mut points: Vec<Pos2> = points.iter().map(|&(x, y)| self.at(x, y)).collect();
        if let Some(&first) = points.first() {
            points.push(first);
        }
        self.painter.add(Shape::line(points, self.stroke));
    }

    fn polygon(&self, points: &[(f32, f32)]) {
        let points: Vec<Pos2> = points.iter().map(|&(x, y)| self.at(x, y)).collect();
        self.painter
            .add(Shape::convex_polygon(points, self.color, Stroke::NONE));
    }

    fn circle(&self, cx: f32, cy: f32, r: f32) {
        self.painter.circle_stroke(
            self.at(cx, cy),
            r * self.scale,
            self.stroke,
        );
    }

    fn dot(&self, cx: f32, cy: f32, r: f32) {
        self.painter
            .circle_filled(self.at(cx, cy), r * self.scale, self.color);
    }

    fn rrect(&self, x: f32, y: f32, w: f32, h: f32, radius: f32) {
        let rect = Rect::from_min_max(self.at(x, y), self.at(x + w, y + h));
        let radius = (radius * self.scale).round().clamp(0.0, 255.0) as u8;
        self.painter.rect_stroke(
            rect,
            CornerRadius::same(radius),
            self.stroke,
            StrokeKind::Middle,
        );
    }

    fn file(&self) {
        self.closed(&[
            (5.5, 2.5),
            (13.5, 2.5),
            (19.0, 8.0),
            (19.0, 21.5),
            (5.5, 21.5),
        ]);
        self.polyline(&[(13.5, 2.5), (13.5, 8.0), (19.0, 8.0)]);
    }

    fn rotated_link(&self, cx: f32, cy: f32, angle: f32) {
        let (s, c) = angle.sin_cos();
        let mut points = Vec::with_capacity(5);
        for &(x, y) in &[(-4.4, -2.3), (2.0, -2.3), (4.4, 0.0), (2.0, 2.3), (-4.4, 2.3), (-6.2, 0.0)] {
            let rx = x * c - y * s;
            let ry = x * s + y * c;
            points.push(self.at(cx + rx, cy + ry));
        }
        self.polyline_closed(points);
    }

    fn arc_points(
        &self,
        cx: f32,
        cy: f32,
        rx: f32,
        ry: f32,
        start_deg: f32,
        end_deg: f32,
    ) -> Vec<Pos2> {
        let mut points = Vec::new();
        let delta = end_deg - start_deg;
        let steps = (delta.abs() / 9.0).ceil().max(2.0) as usize;
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            let a = (start_deg + delta * t).to_radians();
            let (s, c) = a.sin_cos();
            points.push(self.at(cx + c * rx, cy + s * ry));
        }
        points
    }

    fn arc(&self, cx: f32, cy: f32, rx: f32, ry: f32, start_deg: f32, end_deg: f32) {
        self.polyline_closed(self.arc_points(cx, cy, rx, ry, start_deg, end_deg));
    }

    fn ellipse_arc(&self, cx: f32, cy: f32, rx: f32, ry: f32, start_deg: f32, end_deg: f32) {
        let points = self.arc_points(cx, cy, rx, ry, start_deg, end_deg);
        self.painter.add(Shape::line(points, self.stroke));
    }

    fn quad(&self, x0: f32, y0: f32, x1: f32, y1: f32, x2: f32, y2: f32) {
        let mut points = Vec::with_capacity(13);
        for i in 0..=12 {
            let t = i as f32 / 12.0;
            let u = 1.0 - t;
            points.push(self.at(
                u * u * x0 + 2.0 * u * t * x1 + t * t * x2,
                u * u * y0 + 2.0 * u * t * y1 + t * t * y2,
            ));
        }
        self.painter.add(Shape::line(points, self.stroke));
    }
}

pub fn paint_button(
    painter: &Painter,
    rect: Rect,
    icon: Icon,
    color: Color32,
    width: f32,
) {
    let inset = (rect.width().min(rect.height()) * 0.22).min(5.0);
    paint(painter, rect.shrink(inset), icon, color, width);
}
