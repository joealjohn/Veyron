use std::collections::VecDeque;

use eframe::egui::{self, Color32, CornerRadius, Mesh, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2, pos2, vec2};

use crate::theme;

// ---------- formatting ----------

pub fn fmt_bytes(b: u64) -> String {
    const K: f64 = 1024.0;
    let b = b as f64;
    if b >= K * K * K {
        format!("{:.2} GB", b / (K * K * K))
    } else if b >= K * K {
        format!("{:.1} MB", b / (K * K))
    } else if b >= K {
        format!("{:.0} KB", b / K)
    } else {
        format!("{b:.0} B")
    }
}

/// Rates as Task Manager shows them; idle is a plain "0".
pub fn fmt_rate(bps: f64) -> String {
    if bps < 512.0 {
        return "0".into();
    }
    format!("{}/s", fmt_bytes(bps as u64))
}

pub fn fmt_count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub fn fmt_uptime(secs: u64) -> String {
    let (d, h, m) = (secs / 86400, secs / 3600 % 24, secs / 60 % 60);
    if d > 0 { format!("{d} d {h} h") } else { format!("{h} h {m} min") }
}

// ---------- chart ----------

/// Line chart with a fill that fades towards the baseline. The newest sample
/// sits at the right edge; `capacity` samples span the full width.
pub fn chart(p: &Painter, rect: Rect, data: &VecDeque<f32>, max: f32, color: Color32, capacity: usize) {
    chart_faded(p, rect, data, max, color, capacity, 0.0);
}

/// `chart`, fading in over the first `fade` pixels from the left, as
/// Argus's overview cards do so the chart can start right after the text.
pub fn chart_faded(p: &Painter, rect: Rect, data: &VecDeque<f32>, max: f32, color: Color32, capacity: usize, fade: f32) {
    if data.len() < 2 || max <= 0.0 || rect.width() <= 2.0 || rect.height() <= 2.0 {
        return;
    }
    let step = rect.width() / (capacity.max(2) - 1) as f32;
    let x0 = rect.right() - step * (data.len() - 1) as f32;
    let pts: Vec<Pos2> = data
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let t = (v / max).clamp(0.0, 1.0);
            pos2(x0 + i as f32 * step, rect.bottom() - 1.0 - t * (rect.height() - 3.0))
        })
        .collect();

    // 0 at the left edge, 1 once `fade` pixels in (smoothstep).
    let reveal = |x: f32| -> f32 {
        if fade <= 0.0 {
            return 1.0;
        }
        let t = ((x - rect.left()) / fade).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    let mut mesh = Mesh::default();
    for w in pts.windows(2) {
        let i = mesh.vertices.len() as u32;
        mesh.colored_vertex(w[0], theme::alpha(color, 0.28 * reveal(w[0].x)));
        mesh.colored_vertex(w[1], theme::alpha(color, 0.28 * reveal(w[1].x)));
        mesh.colored_vertex(pos2(w[1].x, rect.bottom()), Color32::TRANSPARENT);
        mesh.colored_vertex(pos2(w[0].x, rect.bottom()), Color32::TRANSPARENT);
        mesh.add_triangle(i, i + 1, i + 2);
        mesh.add_triangle(i, i + 2, i + 3);
    }
    p.add(mesh);
    // The faded stretch as single segments, each at its own opacity; the
    // rest as one polyline so its joints stay clean.
    let solid = pts.iter().position(|q| reveal(q.x) >= 1.0).unwrap_or(pts.len() - 1);
    for w in pts[..=solid].windows(2) {
        let a = reveal((w[0].x + w[1].x) / 2.0);
        p.line_segment([w[0], w[1]], Stroke::new(theme::CHART_STROKE, theme::alpha(color, a)));
    }
    if solid + 1 < pts.len() {
        p.add(Shape::line(pts[solid..].to_vec(), Stroke::new(theme::CHART_STROKE, color)));
    }
}

/// Largest value in `data`, but never below `floor` so idle charts stay flat.
pub fn scale(data: &VecDeque<f32>, floor: f32) -> f32 {
    data.iter().copied().fold(floor, f32::max) * 1.1
}

// ---------- glyphs (drawn, so they scale and need no icon font) ----------

pub fn chevron(p: &Painter, c: Pos2, open: bool, color: Color32) {
    let pts = if open {
        vec![c + vec2(-4.0, -2.0), c + vec2(0.0, 2.0), c + vec2(4.0, -2.0)]
    } else {
        vec![c + vec2(-2.0, -4.0), c + vec2(2.0, 0.0), c + vec2(-2.0, 4.0)]
    };
    p.add(Shape::line(pts, Stroke::new(1.3, color)));
}

pub fn sort_arrow(p: &Painter, c: Pos2, desc: bool, color: Color32) {
    let (a, b) = if desc { (-2.0, 2.0) } else { (2.0, -2.0) };
    p.add(Shape::line(vec![c + vec2(-3.5, a), c + vec2(0.0, b), c + vec2(3.5, a)], Stroke::new(1.2, color)));
}

/// Stand-in for a process without an icon: a small program window.
pub fn generic_exe(p: &Painter, r: Rect) {
    let r = r.shrink(2.0);
    p.rect_stroke(r, CornerRadius::same(2), Stroke::new(1.2, theme::GLYPH), StrokeKind::Inside);
    p.line_segment([pos2(r.left(), r.top() + 4.0), pos2(r.right(), r.top() + 4.0)], Stroke::new(1.2, theme::GLYPH));
}

pub fn magnifier(p: &Painter, c: Pos2, color: Color32) {
    p.circle_stroke(c + vec2(-1.5, -1.5), 5.0, Stroke::new(1.3, color));
    p.line_segment([c + vec2(2.2, 2.2), c + vec2(6.0, 6.0)], Stroke::new(1.5, color));
}

#[derive(Clone, Copy, PartialEq)]
pub enum Glyph {
    Minimize,
    Maximize,
    Restore,
    Close,
    Apps,
    Tree,
    List,
    Panel,
    Cpu,
    Memory,
    Disk,
    Network,
    Monitor,
}

pub fn glyph(p: &Painter, c: Pos2, g: Glyph, color: Color32) {
    let s = Stroke::new(1.2, color);
    match g {
        Glyph::Minimize => {
            p.line_segment([c + vec2(-5.0, 0.0), c + vec2(5.0, 0.0)], s);
        }
        Glyph::Maximize => {
            p.rect_stroke(Rect::from_center_size(c, Vec2::splat(10.0)), CornerRadius::same(1), s, StrokeKind::Inside);
        }
        Glyph::Restore => {
            p.rect_stroke(Rect::from_center_size(c + vec2(-1.0, 1.0), Vec2::splat(8.0)), CornerRadius::same(1), s, StrokeKind::Inside);
            p.add(Shape::line(vec![c + vec2(-2.0, -3.0), c + vec2(-2.0, -5.0), c + vec2(5.0, -5.0), c + vec2(5.0, 2.0), c + vec2(3.0, 2.0)], s));
        }
        Glyph::Close => {
            p.line_segment([c + vec2(-5.0, -5.0), c + vec2(5.0, 5.0)], s);
            p.line_segment([c + vec2(5.0, -5.0), c + vec2(-5.0, 5.0)], s);
        }
        Glyph::Apps => {
            for (dx, dy) in [(-3.5, -3.5), (3.5, -3.5), (-3.5, 3.5), (3.5, 3.5)] {
                p.rect_stroke(Rect::from_center_size(c + vec2(dx, dy), Vec2::splat(5.5)), CornerRadius::same(1), s, StrokeKind::Inside);
            }
        }
        Glyph::Tree => {
            p.line_segment([c + vec2(-6.0, -5.0), c + vec2(6.0, -5.0)], s);
            p.add(Shape::line(vec![c + vec2(-4.0, -5.0), c + vec2(-4.0, 5.0), c + vec2(6.0, 5.0)], s));
            p.line_segment([c + vec2(-4.0, 0.0), c + vec2(6.0, 0.0)], s);
        }
        Glyph::List => {
            for dy in [-5.0, 0.0, 5.0] {
                p.circle_filled(c + vec2(-5.5, dy), 1.0, color);
                p.line_segment([c + vec2(-2.5, dy), c + vec2(6.0, dy)], s);
            }
        }
        Glyph::Panel => {
            let r = Rect::from_center_size(c, vec2(14.0, 12.0));
            p.rect_stroke(r, CornerRadius::same(2), s, StrokeKind::Inside);
            p.line_segment([pos2(r.right() - 5.0, r.top()), pos2(r.right() - 5.0, r.bottom())], s);
        }
        Glyph::Cpu => {
            let r = Rect::from_center_size(c, Vec2::splat(12.0));
            p.rect_stroke(r, CornerRadius::same(2), s, StrokeKind::Inside);
            p.rect_stroke(r.shrink(3.5), CornerRadius::same(1), s, StrokeKind::Inside);
            for i in [-3.0, 0.0, 3.0] {
                p.line_segment([c + vec2(i, -6.0), c + vec2(i, -8.5)], s);
                p.line_segment([c + vec2(i, 6.0), c + vec2(i, 8.5)], s);
                p.line_segment([c + vec2(-6.0, i), c + vec2(-8.5, i)], s);
                p.line_segment([c + vec2(6.0, i), c + vec2(8.5, i)], s);
            }
        }
        Glyph::Memory => {
            let r = Rect::from_center_size(c, vec2(16.0, 9.0));
            p.rect_stroke(r, CornerRadius::same(1), s, StrokeKind::Inside);
            for i in [-4.5, -1.5, 1.5, 4.5] {
                p.line_segment([c + vec2(i, -2.0), c + vec2(i, 1.5)], s);
            }
        }
        Glyph::Disk => {
            let r = Rect::from_center_size(c, vec2(16.0, 11.0));
            p.rect_stroke(r, CornerRadius::same(2), s, StrokeKind::Inside);
            p.line_segment([pos2(r.left(), c.y + 1.0), pos2(r.right(), c.y + 1.0)], s);
            p.circle_filled(pos2(r.right() - 3.5, c.y + 3.0), 1.0, color);
        }
        Glyph::Network => {
            for (i, r) in [3.0f32, 6.5, 10.0].iter().enumerate() {
                let n = 10;
                let pts: Vec<Pos2> = (0..=n)
                    .map(|k| {
                        let a = std::f32::consts::PI * (1.25 + 0.5 * k as f32 / n as f32);
                        c + vec2(0.0, 5.0) + vec2(a.cos(), a.sin()) * *r
                    })
                    .collect();
                if i > 0 {
                    p.add(Shape::line(pts, s));
                }
            }
            p.circle_filled(c + vec2(0.0, 4.0), 1.4, color);
        }
        Glyph::Monitor => {
            let r = Rect::from_center_size(c + vec2(0.0, -2.0), vec2(22.0, 15.0));
            p.rect_stroke(r, CornerRadius::same(2), Stroke::new(1.5, color), StrokeKind::Inside);
            p.line_segment([c + vec2(-5.0, 9.0), c + vec2(5.0, 9.0)], Stroke::new(1.5, color));
            p.line_segment([c + vec2(0.0, 5.5), c + vec2(0.0, 9.0)], Stroke::new(1.5, color));
        }
    }
}

/// Square icon button; returns the response. `on` draws the checked state.
pub fn icon_button(ui: &mut egui::Ui, g: Glyph, on: bool, tip: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(34.0, 30.0), egui::Sense::click());
    let p = ui.painter();
    let fill = if on {
        theme::HOVER_STRONG
    } else if resp.hovered() {
        theme::HOVER
    } else {
        Color32::TRANSPARENT
    };
    p.rect_filled(rect, CornerRadius::same(4), fill);
    glyph(p, rect.center(), g, if on { theme::INK } else { theme::INK2 });
    resp.on_hover_text(tip)
}

/// Small rounded pill with a count, as Argus shows next to group names.
pub fn badge(p: &Painter, left: Pos2, n: usize) -> f32 {
    let text = n.to_string();
    let galley = p.layout_no_wrap(text, theme::text(11.0), theme::INK2);
    let w = galley.size().x + 12.0;
    let r = Rect::from_min_size(pos2(left.x, left.y - 9.0), vec2(w.max(20.0), 18.0));
    p.rect_filled(r, CornerRadius::same(9), theme::HOVER_STRONG);
    p.galley(pos2(r.center().x - galley.size().x / 2.0, r.center().y - galley.size().y / 2.0), galley, theme::INK2);
    r.right()
}

/// Veyron's mark (theme::LOGO_*) drawn as shapes into `r`.
pub fn logo(p: &Painter, r: Rect) {
    let k = r.width() / 256.0;
    let at = |q: [f32; 2]| pos2(r.left() + q[0] * k, r.top() + q[1] * k);
    let tile = Rect::from_min_max(at([16.0, 16.0]), at([240.0, 240.0]));
    p.rect_filled(tile, egui::CornerRadius::same((56.0 * k).round() as u8), theme::LOGO_TILE);
    let [a, b, c] = theme::LOGO_POINTS.map(at);
    let w = theme::LOGO_STROKE * k;
    // Left arm, then the right arm over the join; round caps as in the SVG.
    for (from, to, color) in [(a, b, theme::LOGO_LEFT), (b, c, theme::LOGO_RIGHT)] {
        p.line_segment([from, to], Stroke::new(w, color));
        p.circle_filled(from, w / 2.0, color);
        p.circle_filled(to, w / 2.0, color);
    }
}
