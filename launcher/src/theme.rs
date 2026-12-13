//! The launcher's look, after the game's mood: the choice between good and evil. A dark,
//! warm night; golden light on the left (good), a crimson glow on the right (evil); panels of
//! dark stone with a gold rim and small diamond corners; carved stone buttons, a golden one
//! for Play; titles, tabs and buttons in an inscription face (Cinzel, SIL OFL 1.1,
//! `assets/OFL.txt`). Everything is drawn here: no picture or other file of the game is used.

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Frame, Margin, Mesh, Painter, Pos2,
    Rect, Response, Sense, Shadow, Shape, Stroke, StrokeKind, TextStyle, Ui, Vec2, pos2, vec2,
};

pub const NIGHT: Color32 = Color32::from_rgb(17, 13, 11);
pub const STONE: Color32 = Color32::from_rgb(30, 24, 20);
pub const PARCHMENT: Color32 = Color32::from_rgb(234, 222, 196);
pub const DIM: Color32 = Color32::from_rgb(168, 148, 116);
pub const GOLD: Color32 = Color32::from_rgb(214, 176, 92);
pub const GOLD_DIM: Color32 = Color32::from_rgb(120, 96, 52);
pub const GOLD_LIGHT: Color32 = Color32::from_rgb(240, 208, 128);
pub const GOLD_DARK: Color32 = Color32::from_rgb(150, 108, 40);
pub const INK: Color32 = Color32::from_rgb(34, 22, 12);
pub const ERROR: Color32 = Color32::from_rgb(232, 96, 80);
pub const GOOD: Color32 = Color32::from_rgb(150, 200, 120);

/// The inscription face (titles, tabs, buttons).
pub fn display(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("display".into()))
}

fn display_bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("display-bold".into()))
}

pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    for (name, data) in [
        ("cinzel", &include_bytes!("../assets/Cinzel-Regular.ttf")[..]),
        ("cinzel-bold", &include_bytes!("../assets/Cinzel-Bold.ttf")[..]),
    ] {
        fonts.font_data.insert(name.into(), FontData::from_static(data).into());
    }
    // egui's own after Cinzel: for the characters Cinzel lacks
    let fallback = fonts.families[&FontFamily::Proportional].clone();
    for (family, font) in [("display", "cinzel"), ("display-bold", "cinzel-bold")] {
        let mut list = vec![font.to_string()];
        list.extend(fallback.iter().cloned());
        fonts.families.insert(FontFamily::Name(family.into()), list);
    }
    ctx.set_fonts(fonts);

    let mut style = (*ctx.global_style()).clone();
    style.text_styles = [
        (TextStyle::Heading, display(22.0)),
        (TextStyle::Body, FontId::proportional(15.0)),
        (TextStyle::Button, FontId::proportional(15.0)),
        (TextStyle::Small, FontId::proportional(12.0)),
        (TextStyle::Monospace, FontId::monospace(13.0)),
    ]
    .into();
    style.spacing.item_spacing = vec2(10.0, 10.0);
    style.spacing.button_padding = vec2(12.0, 6.0);
    style.spacing.interact_size = vec2(40.0, 28.0);
    style.spacing.combo_width = 260.0;

    let v = &mut style.visuals;
    *v = egui::Visuals::dark();
    v.override_text_color = Some(PARCHMENT);
    v.panel_fill = NIGHT;
    v.window_fill = STONE;
    v.window_stroke = Stroke::new(1.5, GOLD_DIM);
    v.window_corner_radius = CornerRadius::same(3);
    v.menu_corner_radius = CornerRadius::same(3);
    v.popup_shadow = Shadow { offset: [0, 6], blur: 20, spread: 0, color: Color32::from_black_alpha(180) };
    v.extreme_bg_color = Color32::from_rgb(14, 10, 8);
    v.faint_bg_color = STONE;
    v.selection.bg_fill = Color32::from_rgb(110, 80, 34);
    v.selection.stroke = Stroke::new(1.0, GOLD_LIGHT);
    v.hyperlink_color = GOLD_LIGHT;
    v.text_cursor.stroke = Stroke::new(2.0, GOLD_LIGHT);
    let w = &mut v.widgets;
    let radius = CornerRadius::same(2);
    w.noninteractive.bg_stroke = Stroke::new(1.0, GOLD_DIM);
    w.noninteractive.fg_stroke = Stroke::new(1.0, PARCHMENT);
    w.inactive.bg_fill = Color32::from_rgb(40, 32, 26);
    w.inactive.weak_bg_fill = Color32::from_rgb(40, 32, 26);
    w.inactive.bg_stroke = Stroke::new(1.0, GOLD_DIM);
    w.inactive.fg_stroke = Stroke::new(1.0, PARCHMENT);
    w.inactive.corner_radius = radius;
    w.hovered.bg_fill = Color32::from_rgb(58, 46, 34);
    w.hovered.weak_bg_fill = Color32::from_rgb(58, 46, 34);
    w.hovered.bg_stroke = Stroke::new(1.5, GOLD);
    w.hovered.fg_stroke = Stroke::new(1.5, Color32::WHITE);
    w.hovered.corner_radius = radius;
    w.hovered.expansion = 0.0;
    w.active.bg_fill = Color32::from_rgb(78, 60, 38);
    w.active.weak_bg_fill = Color32::from_rgb(78, 60, 38);
    w.active.bg_stroke = Stroke::new(1.5, GOLD_LIGHT);
    w.active.fg_stroke = Stroke::new(1.5, Color32::WHITE);
    w.active.corner_radius = radius;
    w.active.expansion = 0.0;
    w.open = w.hovered;
    ctx.set_global_style(style);
}

/// Colours from left to right across `rect`, at even steps.
fn horizontal(painter: &Painter, rect: Rect, colours: &[Color32]) {
    let mut mesh = Mesh::default();
    let n = colours.len() - 1;
    for (i, &c) in colours.iter().enumerate() {
        let x = rect.left() + rect.width() * i as f32 / n as f32;
        mesh.colored_vertex(pos2(x, rect.top()), c);
        mesh.colored_vertex(pos2(x, rect.bottom()), c);
        if i > 0 {
            let k = (i * 2) as u32;
            mesh.add_triangle(k - 2, k - 1, k);
            mesh.add_triangle(k - 1, k, k + 1);
        }
    }
    painter.add(mesh);
}

/// From `top` to `bottom` down `rect`.
fn vertical(painter: &Painter, rect: Rect, top: Color32, bottom: Color32) {
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), top);
    mesh.colored_vertex(rect.left_bottom(), bottom);
    mesh.colored_vertex(rect.right_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 2, 3);
    painter.add(mesh);
}

/// A soft round light: discs growing outward, each faint, so the middle is the brightest.
fn glow_at(painter: &Painter, centre: Pos2, radius: f32, colour: Color32, steps: u32) {
    for i in 0..steps {
        let r = radius * (1.0 - i as f32 / steps as f32);
        painter.circle_filled(centre, r, colour);
    }
}

/// The window's background: night, golden light from the left, a crimson glow from the right.
pub fn background(painter: &Painter, rect: Rect) {
    horizontal(
        painter,
        rect,
        &[Color32::from_rgb(52, 40, 22), Color32::from_rgb(24, 18, 13), NIGHT, Color32::from_rgb(22, 12, 11), Color32::from_rgb(48, 12, 13)],
    );
    let h = rect.height();
    glow_at(painter, pos2(rect.left() + rect.width() * 0.08, rect.top() + h * 0.12), h * 0.75, Color32::from_rgba_unmultiplied(255, 214, 120, 4), 18);
    glow_at(painter, pos2(rect.right() - rect.width() * 0.06, rect.bottom() - h * 0.15), h * 0.7, Color32::from_rgba_unmultiplied(200, 30, 30, 4), 18);
    let mid = rect.top() + h * 0.55;
    vertical(painter, Rect::from_min_max(pos2(rect.left(), mid), rect.max), Color32::TRANSPARENT, Color32::from_black_alpha(110));
}

fn diamond(painter: &Painter, c: Pos2, r: f32, fill: Color32) {
    let points = vec![pos2(c.x, c.y - r), pos2(c.x + r, c.y), pos2(c.x, c.y + r), pos2(c.x - r, c.y)];
    painter.add(Shape::convex_polygon(points, fill, Stroke::NONE));
}

/// A panel of dark stone: a gold rim, a fine inner line and diamonds at the corners.
pub fn panel(painter: &Painter, rect: Rect) {
    painter.rect_filled(rect, CornerRadius::same(3), Color32::from_rgba_unmultiplied(22, 17, 14, 228));
    painter.rect_stroke(rect, CornerRadius::same(3), Stroke::new(1.5, GOLD_DIM), StrokeKind::Inside);
    painter.rect_stroke(rect.shrink(5.0), CornerRadius::same(2), Stroke::new(1.0, Color32::from_rgba_unmultiplied(214, 176, 92, 36)), StrokeKind::Inside);
    for c in [rect.left_top(), rect.right_top(), rect.left_bottom(), rect.right_bottom()] {
        diamond(painter, c, 6.0, GOLD);
        diamond(painter, c, 2.5, INK);
    }
}

/// The emblem: a disc half light, half dark, each half holding a drop of the other, in a gold
/// ring.
fn emblem(painter: &Painter, c: Pos2, r: f32) {
    painter.circle_filled(c, r, Color32::from_rgb(26, 8, 9));
    let half: Vec<Pos2> = (0..=32)
        .map(|i| {
            let a = std::f32::consts::FRAC_PI_2 + std::f32::consts::PI * i as f32 / 32.0;
            pos2(c.x + r * a.cos(), c.y - r * a.sin())
        })
        .collect();
    painter.add(Shape::convex_polygon(half, PARCHMENT, Stroke::NONE));
    painter.circle_filled(pos2(c.x - r * 0.45, c.y), r * 0.16, Color32::from_rgb(26, 8, 9));
    painter.circle_filled(pos2(c.x + r * 0.45, c.y), r * 0.16, PARCHMENT);
    painter.circle_stroke(c, r, Stroke::new(2.0, GOLD));
    painter.circle_stroke(c, r + 4.0, Stroke::new(1.0, GOLD_DIM));
}

/// The top line: emblem, the game's name, what this is, the launcher's version.
pub fn header(ui: &mut Ui, version: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 54.0), Sense::hover());
    let p = ui.painter();
    emblem(p, pos2(rect.left() + 24.0, rect.center().y), 20.0);
    let x = rect.left() + 60.0;
    let title = p.text(pos2(x, rect.top() + 4.0), Align2::LEFT_TOP, "Black", display_bold(28.0), PARCHMENT);
    let amp = p.text(pos2(title.right() + 8.0, rect.top() + 4.0), Align2::LEFT_TOP, "&", display_bold(28.0), GOLD);
    p.text(pos2(amp.right() + 8.0, rect.top() + 4.0), Align2::LEFT_TOP, "White", display_bold(28.0), Color32::from_rgb(196, 58, 52));
    p.text(pos2(x + 2.0, rect.bottom() - 4.0), Align2::LEFT_BOTTOM, "In Rust neu kompiliert  ·  Launcher", display(12.0), DIM);
    p.text(rect.right_center(), Align2::RIGHT_CENTER, format!("v{version}"), display(13.0), DIM);
}

/// One tab: its name in the inscription face; the one shown in gold, underlined, between two
/// diamonds.
pub fn tab(ui: &mut Ui, text: &str, size: Vec2, on: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let p = ui.painter();
    let hot = ui.is_enabled() && response.hovered();
    if on {
        vertical(p, rect, Color32::TRANSPARENT, Color32::from_rgba_unmultiplied(214, 176, 92, 34));
        let y = rect.bottom() - 1.0;
        p.line_segment([pos2(rect.left() + 10.0, y), pos2(rect.right() - 10.0, y)], Stroke::new(1.5, GOLD));
        diamond(p, pos2(rect.left() + 8.0, y), 3.5, GOLD);
        diamond(p, pos2(rect.right() - 8.0, y), 3.5, GOLD);
    } else if hot {
        let y = rect.bottom() - 1.0;
        p.line_segment([pos2(rect.left() + 16.0, y), pos2(rect.right() - 16.0, y)], Stroke::new(1.0, GOLD_DIM));
    }
    let colour = if on { GOLD_LIGHT } else if hot { PARCHMENT } else { DIM };
    p.text(rect.center(), Align2::CENTER_CENTER, text, display(17.0), colour);
    response
}

/// A section's title: gold inscription and a rule fading to the right.
pub fn section(ui: &mut Ui, text: &str) {
    ui.add_space(2.0);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
    let p = ui.painter();
    diamond(p, pos2(rect.left() + 4.0, rect.center().y), 4.0, GOLD);
    let t = p.text(pos2(rect.left() + 14.0, rect.center().y), Align2::LEFT_CENTER, text, display_bold(16.0), GOLD);
    let line = Rect::from_min_max(pos2(t.right() + 10.0, rect.center().y - 0.5), pos2(rect.right(), rect.center().y + 0.5));
    horizontal(p, line, &[GOLD_DIM, Color32::TRANSPARENT]);
}

/// An explanation in dimmer text.
pub fn note(ui: &mut Ui, text: &str) {
    ui.label(egui::RichText::new(text).color(DIM).size(13.5));
}

/// A carved stone button, as wide as its text; `main`: golden (the one meant to be pressed).
pub fn button(ui: &mut Ui, text: &str) -> Response {
    let font = display(14.0);
    let w = ui.painter().layout_no_wrap(text.to_string(), font, PARCHMENT).size().x + 30.0;
    stone(ui, text, vec2(w.max(90.0), 30.0), false, 14.0)
}

/// A large button (Play, a dialog's answers).
pub fn big_button(ui: &mut Ui, text: &str, size: Vec2, main: bool) -> Response {
    stone(ui, text, size, main, size.y * 0.5)
}

fn stone(ui: &mut Ui, text: &str, size: Vec2, main: bool, font_size: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let p = ui.painter();
    let enabled = ui.is_enabled();
    let hot = enabled && (response.hovered() || response.has_focus());
    let down = enabled && response.is_pointer_button_down_on();
    let fade = |c: Color32| if enabled { c } else { c.gamma_multiply(0.45) };
    let (top, bottom, text_colour, rim) = if main {
        let (t, b) = if hot { (Color32::from_rgb(252, 222, 146), GOLD_DARK) } else { (GOLD_LIGHT, Color32::from_rgb(132, 94, 34)) };
        (t, b, INK, Color32::from_rgb(255, 236, 180))
    } else {
        let (t, b) = if hot { (Color32::from_rgb(76, 62, 46), Color32::from_rgb(44, 35, 27)) } else { (Color32::from_rgb(62, 50, 38), Color32::from_rgb(34, 27, 21)) };
        (t, b, if hot { Color32::WHITE } else { PARCHMENT }, if hot { GOLD } else { GOLD_DIM })
    };
    if hot {
        for i in 1..=5 {
            let a = (40 / i) as u8;
            p.rect_stroke(rect.expand(i as f32 * 1.5), CornerRadius::same(2 + i as u8), Stroke::new(1.5, GOLD.gamma_multiply_u8(a)), StrokeKind::Outside);
        }
    }
    let (top, bottom) = if down { (bottom, top) } else { (top, bottom) };
    vertical(p, rect, fade(top), fade(bottom));
    // the carving: light on the top edge, shadow on the bottom one
    p.line_segment([rect.left_top() + vec2(1.0, 1.0), rect.right_top() + vec2(-1.0, 1.0)], Stroke::new(1.0, fade(Color32::from_white_alpha(40))));
    p.line_segment([rect.left_bottom() + vec2(1.0, -1.0), rect.right_bottom() + vec2(-1.0, -1.0)], Stroke::new(1.0, Color32::from_black_alpha(120)));
    p.rect_stroke(rect, CornerRadius::same(2), Stroke::new(1.5, fade(rim)), StrokeKind::Inside);
    let at = rect.center() + if down { vec2(0.0, 1.0) } else { Vec2::ZERO };
    p.text(at, Align2::CENTER_CENTER, text, if main { display_bold(font_size) } else { display(font_size) }, fade(text_colour));
    response
}

/// Whether a file is there: a green tick or a red cross (drawn: the fonts lack the symbols).
pub fn mark(ui: &mut Ui, ok: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(16.0, 28.0), Sense::hover());
    let c = rect.center();
    let p = ui.painter();
    if ok {
        let s = Stroke::new(2.2, GOOD);
        p.line_segment([pos2(c.x - 6.0, c.y), pos2(c.x - 2.0, c.y + 4.5)], s);
        p.line_segment([pos2(c.x - 2.0, c.y + 4.5), pos2(c.x + 6.0, c.y - 5.0)], s);
    } else {
        let s = Stroke::new(2.2, ERROR);
        p.line_segment([pos2(c.x - 5.0, c.y - 5.0), pos2(c.x + 5.0, c.y + 5.0)], s);
        p.line_segment([pos2(c.x - 5.0, c.y + 5.0), pos2(c.x + 5.0, c.y - 5.0)], s);
    }
    response
}

/// A link in gold, underlined when pointed at.
pub fn link(ui: &mut Ui, text: &str) -> Response {
    let font = FontId::proportional(13.5);
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, GOLD_LIGHT);
    let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::click());
    let hot = response.hovered();
    let colour = if hot { GOLD_LIGHT } else { GOLD };
    ui.painter().galley(rect.min, galley, colour);
    if hot {
        ui.painter().line_segment([rect.left_bottom(), rect.right_bottom()], Stroke::new(1.0, colour));
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

/// A dialog's title.
pub fn dialog_title(ui: &mut Ui, text: &str) {
    ui.label(egui::RichText::new(text).font(display_bold(19.0)).color(GOLD));
}

/// A dialog's frame: stone with a gold rim.
pub fn dialog_frame() -> Frame {
    Frame::new()
        .fill(STONE)
        .stroke(Stroke::new(1.5, GOLD))
        .corner_radius(CornerRadius::same(3))
        .inner_margin(Margin::same(20))
        .shadow(Shadow { offset: [0, 8], blur: 28, spread: 0, color: Color32::from_black_alpha(200) })
}
