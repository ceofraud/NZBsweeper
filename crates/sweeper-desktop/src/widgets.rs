//! Custom-painted pieces of the queue: striped progress bars, round action buttons, color pills,
//! file icons and the speed graph.

use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};

use crate::theme::Palette;

/// The room between buttons side by side: the row buttons, Add NZB and ☰, + and −.
pub const BUTTON_GAP: f32 = 5.0;

pub fn with_alpha(color: Color32, alpha: f32) -> Color32 {
    color.gamma_multiply(alpha)
}

/// The thick, rounded, diagonally striped progress bar of the queue rows, on a `track` that shows
/// whether the download runs.
pub fn striped_progress_bar(ui: &mut Ui, value: f64, color: Color32, track: Color32, p: &Palette) -> Response {
    let height = 13.0;
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let painter = ui.painter();
    let radius = CornerRadius::same((height / 2.0) as u8);
    painter.rect(rect, radius, track, Stroke::new(0.5, with_alpha(p.text, 0.18)), StrokeKind::Inside);
    let fraction = value.clamp(0.0, 1.0) as f32;
    if fraction > 0.0 {
        let width = (rect.width() * fraction).max(height);
        let fill = Rect::from_min_size(rect.min, vec2(width, height));
        painter.rect_filled(fill, radius, color);
        // The bands: wide, slanted and only a shade darker than the bar, kept off the rounded ends.
        let stripes = painter.with_clip_rect(Rect::from_min_max(
            pos2(fill.left() + height / 2.0, fill.top()),
            pos2(fill.right() - height / 2.0, fill.bottom()),
        ));
        let (period, band, slant) = (22.0, 11.0, height * 0.7);
        let mut x = fill.left() - slant;
        while x < fill.right() {
            stripes.add(Shape::convex_polygon(
                vec![pos2(x, fill.bottom()), pos2(x + slant, fill.top()), pos2(x + slant + band, fill.top()), pos2(x + band, fill.bottom())],
                Color32::from_black_alpha(9),
                Stroke::NONE,
            ));
            x += period;
        }
        // The edge in a darker tone of the bar's own color.
        painter.rect_stroke(fill, radius, Stroke::new(1.0, darken(color, 0.72)), StrokeKind::Inside);
    }
    response
}

/// `color` with its red, green and blue scaled by `factor`.
pub fn darken(color: Color32, factor: f32) -> Color32 {
    let f = |c: u8| (c as f32 * factor).round() as u8;
    Color32::from_rgba_unmultiplied(f(color.r()), f(color.g()), f(color.b()), color.a())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Magnifier,
    Pause,
    Check,
    Lock,
    Retry,
    Close,
}

/// Paints `icon` centered in `rect` (about 10 points tall) in `color`.
pub fn paint_icon(painter: &egui::Painter, rect: Rect, icon: Icon, color: Color32) {
    let c = rect.center();
    let s = rect.height() / 20.0; // designed on a 20-point disc
    let stroke = Stroke::new(1.9 * s, color);
    let p = |x: f32, y: f32| pos2(c.x + x * s, c.y + y * s);
    match icon {
        Icon::Magnifier => {
            painter.circle_stroke(p(-1.2, -1.2), 3.4 * s, stroke);
            painter.line_segment([p(1.3, 1.3), p(4.6, 4.6)], Stroke::new(2.2 * s, color));
        }
        Icon::Pause => {
            for x in [-3.6, 1.0] {
                painter.rect_filled(Rect::from_min_size(p(x, -4.3), vec2(2.6 * s, 8.6 * s)), CornerRadius::same(1), color);
            }
        }
        Icon::Check => {
            painter.line(vec![p(-4.2, 0.2), p(-1.2, 3.4), p(4.4, -3.6)], Stroke::new(2.2 * s, color));
        }
        Icon::Lock => {
            painter.rect_filled(Rect::from_min_max(p(-4.2, -0.8), p(4.2, 4.6)), CornerRadius::same(1), color);
            let arc: Vec<Pos2> = (0..=12)
                .map(|i| {
                    let a = std::f32::consts::PI * (i as f32 / 12.0);
                    p(-2.6 * a.cos(), -0.8 - 3.6 * a.sin())
                })
                .collect();
            painter.line(arc, Stroke::new(1.6 * s, color));
        }
        Icon::Retry => {
            let arc: Vec<Pos2> = (0..=16)
                .map(|i| {
                    let a = -0.6 + 4.6 * (i as f32 / 16.0);
                    p(3.8 * a.cos(), 3.8 * a.sin())
                })
                .collect();
            let end = arc[0];
            painter.line(arc, stroke);
            painter.add(Shape::convex_polygon(
                vec![pos2(end.x - 2.6 * s, end.y - 1.0 * s), pos2(end.x + 2.8 * s, end.y - 1.8 * s), pos2(end.x + 0.6 * s, end.y + 3.0 * s)],
                color,
                Stroke::NONE,
            ));
        }
        Icon::Close => {
            let st = Stroke::new(2.0 * s, color);
            painter.line_segment([p(-3.4, -3.4), p(3.4, 3.4)], st);
            painter.line_segment([p(-3.4, 3.4), p(3.4, -3.4)], st);
        }
    }
}

/// The symbols in front of the stats: time left, speed, remaining size, this month.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatIcon {
    Clock,
    Download,
    Remaining,
    Calendar,
}

/// A stats symbol, drawn solid in `color` in a 12-point square.
pub fn stat_icon(ui: &mut Ui, icon: StatIcon, color: Color32) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
    let painter = ui.painter();
    let c = rect.center();
    let stroke = Stroke::new(1.4, color);
    match icon {
        StatIcon::Clock => {
            painter.circle_stroke(c, 5.3, stroke);
            painter.line(vec![c + vec2(0.0, -3.2), c, c + vec2(2.4, 0.0)], Stroke::new(1.3, color));
        }
        StatIcon::Download => {
            painter.rect_filled(Rect::from_center_size(c + vec2(0.0, -2.2), vec2(2.6, 6.0)), CornerRadius::ZERO, color);
            painter.add(Shape::convex_polygon(vec![c + vec2(-4.2, 0.4), c + vec2(4.2, 0.4), c + vec2(0.0, 5.6)], color, Stroke::NONE));
        }
        StatIcon::Remaining => {
            painter.circle_stroke(c, 5.3, stroke);
            painter.line_segment([c + vec2(-2.8, 0.0), c + vec2(1.2, 0.0)], Stroke::new(1.5, color));
            painter.add(Shape::convex_polygon(vec![c + vec2(0.4, -2.6), c + vec2(3.2, 0.0), c + vec2(0.4, 2.6)], color, Stroke::NONE));
        }
        StatIcon::Calendar => {
            let r = Rect::from_center_size(c, vec2(11.0, 9.0));
            painter.rect_filled(Rect::from_min_size(r.min, vec2(r.width(), 2.0)), CornerRadius::ZERO, color);
            painter.rect_stroke(r, CornerRadius::ZERO, Stroke::new(1.0, color), StrokeKind::Inside);
            for i in 1..4 {
                let x = r.left() + r.width() * i as f32 / 4.0;
                painter.vline(x, (r.top() + 2.0)..=r.bottom(), Stroke::new(0.6, color));
            }
            for i in 1..3 {
                let y = r.top() + 2.0 + (r.height() - 2.0) * i as f32 / 3.0;
                painter.hline(r.x_range(), y, Stroke::new(0.6, color));
            }
        }
    }
    response
}

/// The mark on the VPN shield in the stats bar.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ShieldMark {
    /// Through a VPN.
    Check,
    /// Not through a VPN.
    Exclamation,
    /// Waiting for the VPN.
    Cross,
    /// Not known yet: the outline alone.
    Empty,
}

/// A shield, solid in `color` with a white mark, in a 12×13 square (an outline for `Empty`).
pub fn shield_icon(ui: &mut Ui, mark: ShieldMark, color: Color32) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(12.0, 13.0), Sense::hover());
    let painter = ui.painter();
    let c = rect.center();
    let outline = vec![
        c + vec2(0.0, -6.3),
        c + vec2(5.2, -4.5),
        c + vec2(5.0, 0.8),
        c + vec2(0.0, 6.3),
        c + vec2(-5.0, 0.8),
        c + vec2(-5.2, -4.5),
    ];
    if mark == ShieldMark::Empty {
        painter.add(Shape::closed_line(outline, Stroke::new(1.2, color)));
        return response;
    }
    painter.add(Shape::convex_polygon(outline, color, Stroke::NONE));
    let white = Stroke::new(1.4, Color32::WHITE);
    match mark {
        ShieldMark::Check => {
            painter.line(vec![c + vec2(-2.4, -0.3), c + vec2(-0.6, 1.6), c + vec2(2.6, -2.3)], white);
        }
        ShieldMark::Exclamation => {
            painter.line_segment([c + vec2(0.0, -3.4), c + vec2(0.0, 0.5)], white);
            painter.circle_filled(c + vec2(0.0, 2.6), 0.9, Color32::WHITE);
        }
        ShieldMark::Cross => {
            painter.line_segment([c + vec2(-2.2, -2.6), c + vec2(2.2, 1.8)], white);
            painter.line_segment([c + vec2(2.2, -2.6), c + vec2(-2.2, 1.8)], white);
        }
        ShieldMark::Empty => {}
    }
    response
}

/// White glyph on a gray disc, the row action style. Without `clickable` it only shows state.
pub fn circle_button(ui: &mut Ui, icon: Icon, tint: Color32, help: &str, clickable: bool) -> Response {
    let sense = if clickable { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(vec2(18.0, 18.0), sense);
    if ui.is_rect_visible(rect) {
        let alpha = if clickable && response.is_pointer_button_down_on() {
            0.95
        } else if clickable && response.hovered() {
            0.85
        } else {
            0.7
        };
        ui.painter().circle_filled(rect.center(), 9.0, with_alpha(tint, alpha));
        paint_icon(ui.painter(), rect, icon, Color32::WHITE);
    }
    if clickable {
        response.on_hover_text(help).on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response.on_hover_text(help)
    }
}

/// `text` shortened to `width` by cutting out its middle ("Some Long…GROUP"), unchanged when it fits.
pub fn elide_middle(ui: &Ui, text: &str, font: FontId, width: f32) -> String {
    let fits = |s: &str| ui.fonts_mut(|f| f.layout_no_wrap(s.to_owned(), font.clone(), Color32::WHITE).size().x) <= width;
    // An empty text has no middle to cut (and no room makes even "" too wide).
    if text.is_empty() || fits(text) {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    let cut = |keep: usize| {
        let head = keep.div_ceil(2);
        let tail = keep / 2;
        let mut s: String = chars[..head].iter().collect();
        s.push('…');
        s.extend(&chars[chars.len() - tail..]);
        s
    };
    // The most characters that still fit, found by bisection.
    let (mut lo, mut hi) = (0, chars.len() - 1);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if fits(&cut(mid)) { lo = mid } else { hi = mid - 1 }
    }
    cut(lo)
}

/// A vertical gradient filling `rect`, as selected rows are drawn.
pub fn vertical_gradient(painter: &egui::Painter, rect: Rect, top: Color32, bottom: Color32) {
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), top);
    mesh.colored_vertex(rect.left_bottom(), bottom);
    mesh.colored_vertex(rect.right_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 3, 2);
    painter.add(Shape::mesh(mesh));
}

/// The priority mark under a waiting download's buttons: a green triangle up for high, a red one
/// down for low, a gray dash for normal.
pub fn priority_mark(painter: &egui::Painter, rect: Rect, priority: sweeper_core::JobPriority, p: &Palette) {
    use sweeper_core::JobPriority;
    let r = rect.shrink2(vec2(3.0, 0.5));
    match priority {
        JobPriority::High => {
            painter.add(Shape::convex_polygon(vec![r.left_bottom(), r.center_top(), r.right_bottom()], Color32::from_rgb(0x86, 0xC3, 0x51), Stroke::NONE));
        }
        JobPriority::Low => {
            painter.add(Shape::convex_polygon(vec![r.left_top(), r.right_top(), r.center_bottom()], Color32::from_rgb(0xEA, 0x3D, 0x03), Stroke::NONE));
        }
        JobPriority::Normal => {
            let line = Rect::from_center_size(r.center(), vec2(r.width(), 2.0));
            painter.rect_filled(line, CornerRadius::ZERO, with_alpha(p.gray, 0.8));
        }
    }
}

/// A macOS segmented control: segments in a rounded gray track, the selected
/// one raised in white, hairline dividers between the others.
pub fn segmented<T: Copy + PartialEq>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) -> Response {
    let p = crate::theme::palette_ui(ui);
    let font = FontId::proportional(13.0);
    let pad = 12.0;
    let height = 22.0;
    let galleys: Vec<_> =
        options.iter().map(|(_, label)| ui.painter().layout_no_wrap((*label).to_owned(), font.clone(), p.text)).collect();
    let widths: Vec<f32> = galleys.iter().map(|g| g.size().x + 2.0 * pad).collect();
    let (rect, response) = ui.allocate_exact_size(vec2(widths.iter().sum(), height), Sense::hover());
    let painter = ui.painter();
    painter.rect(rect, CornerRadius::same(6), with_alpha(p.text, 0.06), Stroke::new(0.5, with_alpha(p.text, 0.12)), StrokeKind::Inside);
    let selected = options.iter().position(|(o, _)| *o == *value);
    let mut x = rect.left();
    let mut clicked = None;
    for (i, ((option, label), galley)) in options.iter().zip(galleys).enumerate() {
        let segment = Rect::from_min_size(pos2(x, rect.top()), vec2(widths[i], height));
        let hit = ui.interact(segment, ui.scope_id().with(("segment", *label)), Sense::click());
        if Some(i) == selected {
            painter.rect(segment.shrink(1.5), CornerRadius::same(5), p.field, Stroke::new(0.5, with_alpha(p.text, 0.18)), StrokeKind::Outside);
        } else if hit.hovered() {
            painter.rect_filled(segment.shrink(1.5), CornerRadius::same(5), with_alpha(p.text, 0.05));
        }
        // Dividers only between two unselected segments.
        if i > 0 && Some(i) != selected && Some(i - 1) != selected {
            painter.vline(x, segment.y_range().shrink(5.0), Stroke::new(1.0, with_alpha(p.text, 0.15)));
        }
        painter.galley(segment.center() - galley.size() / 2.0, galley, p.text);
        if hit.clicked() {
            clicked = Some(*option);
        }
        x += widths[i];
    }
    if let Some(option) = clicked {
        *value = option;
    }
    response
}

/// A checkbox as on macOS: blue with a white check when on, white when off.
pub fn checkbox(ui: &mut Ui, checked: &mut bool, text: impl Into<egui::WidgetText>) -> Response {
    let p = crate::theme::palette_ui(ui);
    let text = text.into();
    let size = 14.0;
    let gap = ui.spacing().icon_spacing.max(6.0);
    let galley = (!text.is_empty()).then(|| text.into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, egui::TextStyle::Button));
    let width = size + galley.as_ref().map_or(0.0, |g| gap + g.size().x);
    let height = galley.as_ref().map_or(size, |g| g.size().y).max(ui.spacing().interact_size.y);
    let (rect, mut response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    if response.clicked() {
        *checked = !*checked;
        response.mark_changed();
    }
    let label = galley.as_ref().map_or(String::new(), |g| g.text().to_owned());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), *checked, &label));
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let b = Rect::from_center_size(pos2(rect.left() + size / 2.0, rect.center().y), Vec2::splat(size));
        if *checked {
            let fill = if response.is_pointer_button_down_on() { p.selection } else { p.accent };
            painter.rect_filled(b, CornerRadius::same(3), fill);
            let s = size / 14.0;
            let c = b.center();
            painter.line(vec![pos2(c.x - 3.6 * s, c.y + 0.2 * s), pos2(c.x - 1.0 * s, c.y + 2.8 * s), pos2(c.x + 3.8 * s, c.y - 3.2 * s)], Stroke::new(1.8 * s, Color32::WHITE));
        } else {
            let border = if response.hovered() { with_alpha(p.text, 0.4) } else { with_alpha(p.text, 0.25) };
            painter.rect(b, CornerRadius::same(3), p.field, Stroke::new(1.0, border), StrokeKind::Inside);
        }
        if let Some(galley) = galley {
            let pos = pos2(b.right() + gap, rect.center().y - galley.size().y / 2.0);
            painter.galley(pos, galley, ui.visuals().text_color());
        }
    }
    response
}

/// A form label right-aligned in a column of `width`, against its field.
pub fn form_label(ui: &mut Ui, text: impl Into<egui::WidgetText>, width: f32) -> Response {
    let text = text.into();
    ui.allocate_ui_with_layout(vec2(width, ui.spacing().interact_size.y), egui::Layout::right_to_left(egui::Align::Center), |ui| ui.label(text)).inner
}

/// A colored capsule, as group swatches are drawn.
pub fn pill(painter: &egui::Painter, rect: Rect, color: Color32) {
    let radius = CornerRadius::same((rect.height() / 2.0) as u8);
    painter.rect(rect, radius, color, Stroke::new(0.5, Color32::from_black_alpha(77)), StrokeKind::Inside);
}

pub fn pill_widget(ui: &mut Ui, color: Color32, size: Vec2) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    pill(ui.painter(), rect, color);
    response
}

/// The group marker in front of each title: a glossy ball, lighter at the top, with a dark rim.
pub fn group_dot(ui: &mut Ui, color: Color32) -> Response {
    let size = 13.0;
    let (rect, response) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let painter = ui.painter();
    let (center, radius) = (rect.center(), size / 2.0);
    let top = lerp_color(color, Color32::WHITE, 0.35);
    let bottom = darken(color, 0.95);
    let mut mesh = egui::Mesh::default();
    let shade = |y: f32| lerp_color(top, bottom, ((y - (center.y - radius)) / size).clamp(0.0, 1.0));
    mesh.colored_vertex(center, shade(center.y));
    let segments = 32;
    for i in 0..=segments {
        let angle = i as f32 / segments as f32 * std::f32::consts::TAU;
        let point = center + radius * vec2(angle.cos(), angle.sin());
        mesh.colored_vertex(point, shade(point.y));
        if i > 0 {
            mesh.add_triangle(0, i, i + 1);
        }
    }
    painter.add(Shape::mesh(mesh));
    painter.circle_stroke(center, radius - 0.5, Stroke::new(1.0, darken(color, 0.45)));
    response
}

/// A document with a folded corner and the extension printed on it; a folder for `None`.
pub fn file_icon(ui: &mut Ui, size: f32, name: Option<&str>, dimmed: bool, p: &Palette) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let painter = ui.painter();
    let fade = if dimmed { 0.45 } else { 1.0 };
    match name {
        None => {
            // Folder: tab plus body.
            let body = Rect::from_min_max(pos2(rect.left() + size * 0.04, rect.top() + size * 0.26), pos2(rect.right() - size * 0.04, rect.bottom() - size * 0.12));
            let tab = Rect::from_min_size(pos2(body.left(), body.top() - size * 0.09), vec2(size * 0.38, size * 0.16));
            let blue = with_alpha(Color32::from_rgb(0x5A, 0xB4, 0xF0), fade);
            painter.rect_filled(tab, CornerRadius::same(2), with_alpha(Color32::from_rgb(0x3E, 0x9C, 0xE0), fade));
            painter.rect_filled(body, CornerRadius::same(3), blue);
            painter.rect_filled(
                Rect::from_min_max(pos2(body.left(), body.top() + size * 0.08), body.max),
                CornerRadius::same(3),
                with_alpha(Color32::from_rgb(0x74, 0xC4, 0xF6), fade),
            );
        }
        Some(name) => {
            let ext = name.rsplit_once('.').map(|(_, e)| e.to_uppercase()).filter(|e| e.len() <= 5 && !e.is_empty());
            let doc = Rect::from_min_max(pos2(rect.left() + size * 0.17, rect.top() + size * 0.04), pos2(rect.right() - size * 0.17, rect.bottom() - size * 0.04));
            let fold = size * 0.22;
            let paper = with_alpha(Color32::from_rgb(0xFA, 0xFA, 0xFA), fade);
            let edge = Stroke::new(1.0, with_alpha(Color32::from_rgb(0xB8, 0xB8, 0xBC), fade));
            let outline = vec![
                doc.left_top(),
                pos2(doc.right() - fold, doc.top()),
                pos2(doc.right(), doc.top() + fold),
                doc.right_bottom(),
                doc.left_bottom(),
            ];
            painter.add(Shape::convex_polygon(outline.clone(), paper, Stroke::NONE));
            painter.add(Shape::closed_line(outline, edge));
            painter.add(Shape::convex_polygon(
                vec![pos2(doc.right() - fold, doc.top()), pos2(doc.right(), doc.top() + fold), pos2(doc.right() - fold, doc.top() + fold)],
                with_alpha(Color32::from_rgb(0xDD, 0xDD, 0xE2), fade),
                edge,
            ));
            // A few gray text lines and the extension below them, as the system's document icons have.
            let ink = with_alpha(Color32::from_gray(0xB4), fade);
            let lines_top = doc.top() + doc.height() * 0.3;
            for i in 0..3 {
                let y = lines_top + i as f32 * size * 0.09;
                let right = if i == 2 { doc.center().x + doc.width() * 0.1 } else { doc.right() - doc.width() * 0.22 };
                painter.hline((doc.left() + doc.width() * 0.22)..=right, y, Stroke::new((size * 0.035).max(1.0), ink));
            }
            if let Some(ext) = ext.filter(|_| size >= 36.0) {
                painter.text(pos2(doc.center().x, doc.bottom() - size * 0.08), Align2::CENTER_BOTTOM, ext, FontId::proportional(size * 0.16), ink);
            } else {
                let _ = p;
            }
        }
    }
    response
}

/// The download speed of the last two minutes as a filled line, scaled to its peak.
pub fn speed_graph(ui: &mut Ui, samples: &[i64], size: Vec2, p: &Palette) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::ZERO, p.field);
    let peak = samples.iter().copied().max().unwrap_or(0).max(1);
    let inner = rect.shrink(2.0);
    if samples.len() > 1 {
        let step = inner.width() / (samples.len() - 1) as f32;
        // The peak reaches 75% of the height, leaving the top for the peak label.
        let scale = inner.height() * 0.75 / peak as f32;
        let points: Vec<Pos2> =
            samples.iter().enumerate().map(|(i, s)| pos2(inner.left() + i as f32 * step, inner.bottom() - *s as f32 * scale)).collect();
        let mut mesh = egui::Mesh::default();
        let top = with_alpha(p.green, 0.45);
        let bottom = with_alpha(p.green, 0.08);
        for (i, point) in points.iter().enumerate() {
            let t = (inner.bottom() - point.y) / inner.height();
            mesh.colored_vertex(*point, lerp_color(bottom, top, t / 0.75));
            mesh.colored_vertex(pos2(point.x, inner.bottom()), bottom);
            if i > 0 {
                let b = (i as u32) * 2;
                mesh.add_triangle(b - 2, b - 1, b);
                mesh.add_triangle(b - 1, b + 1, b);
            }
        }
        painter.add(Shape::mesh(mesh));
        painter.line(points, Stroke::new(1.2, p.green));
    }
    if samples.last().copied().unwrap_or(0) > 0 || peak > 1 {
        painter.text(rect.right_top() + vec2(-3.0, 2.0), Align2::RIGHT_TOP, crate::format::speed(peak), FontId::proportional(9.0), p.secondary);
    }
    painter.rect_stroke(rect, CornerRadius::ZERO, Stroke::new(1.0, with_alpha(p.text, 0.2)), StrokeKind::Inside);
    response
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_premultiplied(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()), l(a.a(), b.a()))
}

/// A titled, lightly filled box, as the preference panes group their options.
pub fn preference_box<R>(ui: &mut Ui, title: Option<&str>, p: &Palette, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.vertical(|ui| {
        if let Some(title) = title {
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.add_space(6.0);
                ui.label(title);
            });
        }
        egui::Frame::new()
            .fill(with_alpha(p.text, 0.04))
            .stroke(Stroke::new(1.0, with_alpha(p.text, 0.08)))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(egui::Margin::same(12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                add(ui)
            })
            .inner
    })
    .inner
}

/// A section title over a hairline.
pub fn section_title(ui: &mut Ui, title: &str) {
    ui.label(egui::RichText::new(title).size(13.0));
    ui.separator();
}
