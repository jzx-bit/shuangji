use eframe::egui::{
    Align, Align2, Button, Color32, CursorIcon, FontId, Frame, Layout, Margin, Painter, Pos2, Rect,
    Response, RichText, Sense, Stroke, StrokeKind, Ui, pos2, text::LayoutJob, vec2,
};

use super::palette;
use eframe::egui::{self, Context};

pub(super) fn heading_font(size: f32) -> FontId {
    FontId::new(size, egui::FontFamily::Name("heading".into()))
}

pub(super) fn heading(text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text)
        .font(heading_font(size))
        .color(palette().ink)
}

pub(super) fn focus_ring(ui: &Ui, response: &Response, rect: Rect, radius: u8) {
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            radius,
            Stroke::new(1.8, palette().accent),
            StrokeKind::Inside,
        );
    }
}

pub(super) fn project_color(id: i64) -> Color32 {
    let colors = palette().project_colors;
    colors[id.rem_euclid(colors.len() as i64) as usize]
}

pub(super) fn detail_width(ctx: &Context) -> f32 {
    (ctx.content_rect().width() * 0.294).clamp(326., 412.)
        + ((ctx.content_rect().width() - 1600.) * 0.065).clamp(0., 64.)
}

pub(super) fn transition(ctx: &Context, id: egui::Id, active: bool) -> f32 {
    let time = if ctx.style().animation_time > 0. {
        0.14
    } else {
        0.
    };
    ctx.animate_bool_with_time_and_easing(id, active, time, egui::emath::easing::quadratic_in_out)
}

pub(super) fn expansion(ctx: &Context, id: egui::Id, expanded: bool) -> f32 {
    let time = if ctx.style().animation_time > 0. {
        0.215
    } else {
        0.
    };
    ctx.animate_bool_with_time_and_easing(id, expanded, time, egui::emath::easing::quadratic_in_out)
}

// Share one clock across central panels. A change of data, a caret blink or an
// autosave must not replay the transition for the same page.
pub(super) fn page_transition(ui: &mut Ui, key: impl std::hash::Hash) {
    fade(ui, egui::Id::new("workspace_page"), egui::Id::new(key));
}

pub(super) fn reveal(ui: &mut Ui, key: impl std::hash::Hash) {
    fade(ui, ui.id().with("reveal"), egui::Id::new(key));
}

fn fade(ui: &mut Ui, id: egui::Id, current: egui::Id) {
    let now = ui.input(|i| i.time);
    let start = ui.data_mut(|data| {
        let previous = data.get_temp_mut_or_insert_with(id, || (current, f64::NEG_INFINITY));
        if previous.0 != current {
            *previous = (current, now);
        }
        previous.1
    });
    let elapsed = ((now - start) / 0.19) as f32;
    if elapsed < 1. && ui.style().animation_time > 0. {
        let t = egui::emath::easing::quadratic_out(elapsed.max(0.));
        ui.multiply_opacity(0.36 + 0.64 * t);
        ui.ctx().request_repaint();
    }
}

#[derive(Clone, Copy)]
pub(super) enum Icon {
    Sun,
    Tasks,
    Done,
    Calendar,
    Gantt,
    Memo,
    Search,
    Chat,
    Close,
    Plus,
    Appearance,
    Help,
    Info,
    Panel,
    Week,
    Summary,
    Matrix,
    Focus,
    Habits,
    Backup,
    Tag,
    Sort,
    Board,
    Scenery,
    Link,
    Terminal,
    Arrow,
    Chevron,
    Clock,
    Bell,
    Pin,
}

#[derive(Clone, Copy)]
pub(super) enum NavGlyph {
    Icon(Icon),
    Project(Color32),
}

pub(super) fn page_frame() -> Frame {
    Frame::new().fill(palette().page()).inner_margin(Margin {
        left: 24,
        right: 24,
        top: 12,
        bottom: 20,
    })
}

pub(super) fn sheet() -> Frame {
    let p = palette();
    card().fill(if p.picture() {
        p.surface.gamma_multiply(0.84)
    } else {
        p.surface
    })
}

pub(super) fn card() -> Frame {
    Frame::new()
        .fill(palette().surface)
        .stroke(Stroke::new(1.0, palette().border))
        .corner_radius(14)
}

pub(super) fn page_heading(
    ui: &mut Ui,
    title: &str,
    detail: Option<&str>,
    actions: impl FnOnce(&mut Ui),
) {
    ui.horizontal(|ui| {
        let name_width = (ui.available_width() - 133.0).max(88.0);
        let (rect, response) = ui.allocate_exact_size(vec2(name_width, 44.), Sense::hover());
        let p = palette();
        let galley = ui
            .painter()
            .layout_no_wrap(title.into(), heading_font(25.), p.ink);
        if galley.size().x <= name_width {
            let left = rect.left() + galley.size().x + 16.;
            ui.painter().galley(
                rect.left_center() - vec2(0., galley.size().y / 2.),
                galley,
                p.ink,
            );
            if let Some(detail) = detail {
                if rect.right() - left >= 68. {
                    let clipped = paint_line(
                        ui.painter(),
                        Rect::from_min_max(pos2(left, rect.top() + 4.), rect.max),
                        detail,
                        13.,
                        p.muted,
                    );
                    if clipped {
                        response.on_hover_text(detail);
                    }
                } else {
                    response.on_hover_text(detail);
                }
            }
        } else {
            bold_line(ui.painter(), rect, title, 25., p.ink);
            response.on_hover_text(title);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), actions);
    });
}

/// A labeled control with a full row hit target. The switch position and
/// check mark convey state independently of the user's accent color.
pub(super) fn toggle<'a>(label: &'a str, value: &'a mut bool) -> impl egui::Widget + 'a {
    move |ui: &mut Ui| {
        let (r, mut response) =
            ui.allocate_exact_size(vec2(ui.available_width(), 34.), Sense::click());
        if response.clicked() {
            *value = !*value;
            response.mark_changed();
        }
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), *value, label)
        });
        let p = palette();
        let t = transition(ui.ctx(), response.id.with("switch"), *value);
        let hover = transition(ui.ctx(), response.id.with("hover"), response.hovered());
        let track = Rect::from_center_size(r.right_center() - vec2(22., 0.), vec2(38., 22.));
        let color = p.control.lerp_to_gamma(p.accent, t);
        let knob = track.center() + vec2(16. * t - 8., 0.);
        let brush = ui.painter();
        paint_line(
            brush,
            Rect::from_min_max(r.min, pos2(track.left() - 10., r.bottom())),
            label,
            14.5,
            p.ink,
        );
        brush.rect_filled(track, 11, color);
        brush.circle_filled(knob, 8. + hover * 0.75, p.on_accent);
        if t > 0. {
            super::draw_check(brush, knob, color.gamma_multiply(t), 0.55);
        }
        focus_ring(ui, &response, track.expand(3.), 14);
        response.on_hover_cursor(CursorIcon::PointingHand)
    }
}

// A title is still one logical line (Enter submits it), but long titles
// wrap visually. Limit their height to keep the editor actions accessible.
pub(super) fn title_input(
    ui: &mut Ui,
    key: impl std::hash::Hash,
    title: &mut String,
    size: f32,
    hint: &str,
    limit: usize,
) -> Response {
    let lines = if ui.available_height() < 390. { 2. } else { 3. };
    let font = heading_font(size);
    let height = ui.fonts_mut(|fonts| fonts.row_height(&font)) * lines + 6.;
    egui::ScrollArea::vertical()
        .id_salt(&key)
        .max_height(height)
        .min_scrolled_height(26.)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            let mut layouter = |ui: &Ui, text: &dyn egui::TextBuffer, width| {
                ui.painter()
                    .layout(text.as_str().to_owned(), font.clone(), palette().ink, width)
            };
            ui.add(
                egui::TextEdit::singleline(title)
                    .id_salt(("title", &key))
                    .font(font.clone())
                    .layouter(&mut layouter)
                    .clip_text(false)
                    .return_key(None)
                    .hint_text(RichText::new(hint).weak())
                    .frame(false)
                    .margin(Margin::symmetric(1, 5))
                    .desired_width(f32::INFINITY)
                    .char_limit(limit),
            )
        })
        .inner
}

pub(super) fn primary_button(text: &str) -> Button<'_> {
    Button::new(RichText::new(text).size(14.).color(palette().on_accent))
        .fill(palette().accent)
        .corner_radius(10)
        .stroke(Stroke::NONE)
        .min_size(vec2(92.0, 38.0))
}

pub(super) fn icon_button(ui: &mut Ui, glyph: Icon, hint: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(29.0, 29.0), Sense::click());
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), hint));
    let hover = transition(ui.ctx(), response.id.with("hover"), response.hovered());
    focus_ring(ui, &response, rect, 7);
    if hover > 0. {
        ui.painter().rect_filled(
            rect.shrink(if response.is_pointer_button_down_on() {
                2.
            } else {
                0.
            }),
            7,
            palette().selected.gamma_multiply(hover),
        );
    }
    paint_icon(
        ui.painter(),
        glyph,
        rect.center(),
        palette().muted.lerp_to_gamma(palette().accent, hover),
    );
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(hint)
}

pub(super) fn nav_item(
    ui: &mut Ui,
    glyph: NavGlyph,
    title: &str,
    count: usize,
    selected: bool,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 37.), Sense::click());
    let hover = transition(ui.ctx(), response.id.with("hover"), response.hovered());
    let p = palette();
    let active = transition(ui.ctx(), response.id.with("selected"), selected);
    if active > 0. || hover > 0. {
        let fill = p
            .surface
            .lerp_to_gamma(p.selected, active)
            .gamma_multiply(active.max(hover * 0.92));
        ui.painter().rect_filled(
            rect,
            9,
            if response.is_pointer_button_down_on() {
                p.border
            } else {
                fill
            },
        );
    }
    focus_ring(ui, &response, rect, 9);
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            ui.is_enabled(),
            selected,
            format!("{title} {count}"),
        )
    });
    let color = p.ink.lerp_to_gamma(p.accent, active);
    let anchor = rect.left_center() + vec2(20., 0.);
    match glyph {
        NavGlyph::Icon(icon) => paint_icon(
            ui.painter(),
            icon,
            anchor,
            p.muted.lerp_to_gamma(p.accent, active),
        ),
        NavGlyph::Project(ink) => {
            let body = Rect::from_center_size(anchor + vec2(0., 1.), vec2(16., 11.5));
            ui.painter().rect_filled(
                Rect::from_min_size(body.min - vec2(0., 2.), vec2(8., 6.)),
                2,
                ink,
            );
            ui.painter()
                .rect_filled(body, 3, ink.lerp_to_gamma(p.surface, 0.15));
        }
    }
    let count_str = count.to_string();
    let badge_width = if count > 0 {
        (count_str.len() as f32 * 7.5 + 10.).max(23.)
    } else {
        0.
    };
    let text_rect = Rect::from_min_max(
        rect.min + vec2(39., 0.),
        rect.max - vec2(badge_width + 13., 0.),
    );
    let clipped = if selected {
        bold_line(ui.painter(), text_rect, title, 14., color)
    } else {
        paint_line(ui.painter(), text_rect, title, 14., color)
    };
    if count > 0 {
        let badge = Rect::from_center_size(
            rect.right_center() - vec2(badge_width / 2. + 9., 0.),
            vec2(badge_width, 21.),
        );
        if selected {
            ui.painter().rect_filled(badge, 7, p.surface);
        }
        ui.painter().text(
            badge.center(),
            Align2::CENTER_CENTER,
            count_str,
            FontId::proportional(12.5),
            if selected { p.accent } else { p.muted },
        );
    }
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    if clipped {
        response.on_hover_text(title)
    } else {
        response
    }
}

pub(super) fn text_line(ui: &Ui, rect: Rect, text: &str, size: f32, color: Color32) {
    paint_line(ui.painter(), rect, text, size, color);
}

pub(super) fn paint_line(
    painter: &Painter,
    rect: Rect,
    text: &str,
    size: f32,
    color: Color32,
) -> bool {
    fitted_line(painter, rect, text, FontId::proportional(size), color)
}

pub(super) fn bold_line(
    painter: &Painter,
    rect: Rect,
    text: &str,
    size: f32,
    color: Color32,
) -> bool {
    fitted_line(painter, rect, text, heading_font(size), color)
}

fn fitted_line(painter: &Painter, rect: Rect, text: &str, font: FontId, color: Color32) -> bool {
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap.max_width = rect.width().max(0.0);
    job.wrap.max_rows = 1;
    let galley = painter.layout_job(job);
    let clipped = galley.elided;
    painter.with_clip_rect(rect).galley(
        pos2(rect.left(), rect.center().y - galley.size().y / 2.0),
        galley,
        color,
    );
    clipped
}

pub(super) fn paint_icon(painter: &Painter, icon: Icon, center: Pos2, color: Color32) {
    let stroke = Stroke::new(1.45, color);
    let line = |a: (f32, f32), b: (f32, f32)| {
        painter.line_segment([center + vec2(a.0, a.1), center + vec2(b.0, b.1)], stroke);
    };
    let outline = |width: f32, height: f32| {
        painter.rect_stroke(
            Rect::from_center_size(center, vec2(width, height)),
            2,
            stroke,
            StrokeKind::Inside,
        );
    };
    match icon {
        Icon::Board => {
            for (x, h) in [(-6., 11.), (0., 15.), (6., 8.)] {
                painter.rect_stroke(
                    Rect::from_min_size(center + vec2(x - 2., -7.), vec2(4.5, h)),
                    1.5,
                    stroke,
                    StrokeKind::Inside,
                );
            }
        }
        Icon::Bell => {
            let points = [
                (-7., 4.),
                (-5., 1.5),
                (-5., -2.5),
                (-4., -5.),
                (-2., -6.5),
                (0., -7.),
                (2., -6.5),
                (4., -5.),
                (5., -2.5),
                (5., 1.5),
                (7., 4.),
                (-7., 4.),
            ];
            painter.add(egui::Shape::line(
                points
                    .into_iter()
                    .map(|(x, y)| center + vec2(x, y))
                    .collect(),
                stroke,
            ));
            line((-1.6, 7.), (1.6, 7.));
        }
        Icon::Terminal => {
            outline(17., 14.);
            line((-5., -2.5), (-2., 0.));
            line((-2., 0.), (-5., 2.5));
            line((0., 2.5), (4., 2.5));
        }
        Icon::Link => {
            line((-2., 2.), (2., -2.));
            painter.add(egui::Shape::line(
                vec![
                    center + vec2(-4., 0.),
                    center + vec2(-7., 3.),
                    center + vec2(-7., 5.),
                    center + vec2(-5., 7.),
                    center + vec2(-3., 7.),
                    center + vec2(0., 4.),
                ],
                stroke,
            ));
            painter.add(egui::Shape::line(
                vec![
                    center + vec2(4., 0.),
                    center + vec2(7., -3.),
                    center + vec2(7., -5.),
                    center + vec2(5., -7.),
                    center + vec2(3., -7.),
                    center + vec2(0., -4.),
                ],
                stroke,
            ));
        }
        Icon::Scenery => {
            outline(17., 14.);
            painter.circle_filled(center + vec2(3.5, -2.5), 1.5, color);
            line((-7., 4.), (-2., -1.));
            line((-2., -1.), (5., 6.));
        }
        Icon::Arrow => {
            line((-7., 0.), (7., 0.));
            line((1., -6.), (7., 0.));
            line((7., 0.), (1., 6.));
        }
        Icon::Chevron => {
            line((-2., -4.), (2., 0.));
            line((2., 0.), (-2., 4.));
        }
        Icon::Clock => {
            painter.circle_stroke(center, 7., stroke);
            line((0., -4.), (0., 0.));
            line((0., 0.), (3., 2.));
        }
        Icon::Pin => {
            line((-2., -5.), (5., 2.));
            line((0., -7.), (7., 0.));
            line((0., -7.), (-4., -1.));
            line((7., 0.), (1., 4.));
            line((-6., -1.), (1., 6.));
            line((-2.5, 2.5), (-7., 7.));
        }
        Icon::Panel => {
            outline(16., 14.);
            line((-2., -6.), (-2., 6.));
            line((-6., -3.), (-4., -3.));
            line((-6., 0.), (-4., 0.));
        }
        Icon::Week => {
            outline(15.0, 15.0);
            painter.text(
                center,
                Align2::CENTER_CENTER,
                "7",
                FontId::proportional(11.0),
                color,
            );
        }
        Icon::Summary => {
            for (x, top) in [(-5.0, 1.0), (0.0, -3.0), (5.0, -7.0)] {
                line((x, top), (x, 6.0));
            }
            line((-8.0, 7.0), (8.0, 7.0));
        }
        Icon::Matrix => {
            for x in [-4.4, 4.4] {
                for y in [-4.4, 4.4] {
                    painter.rect_stroke(
                        Rect::from_center_size(center + vec2(x, y), vec2(6., 6.)),
                        1.5,
                        stroke,
                        StrokeKind::Inside,
                    );
                }
            }
        }
        Icon::Focus => {
            painter.circle_stroke(center, 7.5, stroke);
            painter.circle_stroke(center, 3.5, stroke);
            line((0., 0.), (7., -7.));
        }
        Icon::Habits => {
            for x in [-5., 0., 5.] {
                for y in [-5., 0., 5.] {
                    if x + y < 5.0 {
                        painter.circle_filled(center + vec2(x, y), 1.6, color);
                    } else {
                        painter.circle_stroke(center + vec2(x, y), 1.4, Stroke::new(1., color));
                    }
                }
            }
        }
        Icon::Backup => {
            line((-7., 2.), (-7., 7.));
            line((7., 2.), (7., 7.));
            line((-7., 7.), (7., 7.));
            line((0., -7.), (0., 3.));
            line((-4., -1.), (0., 3.));
            line((4., -1.), (0., 3.));
        }
        Icon::Tag => {
            for x in [-3.0, 3.0] {
                line((x + 1.5, -7.), (x - 1.5, 7.));
            }
            for y in [-2.6, 2.6] {
                line((-7., y), (7., y));
            }
        }
        Icon::Sort => {
            for (y, end) in [(-5., 7.), (0., 3.), (5., -1.)] {
                line((-7., y), (end, y));
            }
        }
        Icon::Sun => {
            painter.circle_stroke(center, 3.5, stroke);
            for axis in [
                vec2(1.0, 0.0),
                vec2(0.0, 1.0),
                vec2(0.7, 0.7),
                vec2(-0.7, 0.7),
            ] {
                for direction in [-1.0, 1.0] {
                    painter.line_segment(
                        [
                            center + axis * direction * 5.5,
                            center + axis * direction * 7.5,
                        ],
                        stroke,
                    );
                }
            }
        }
        Icon::Tasks => {
            for y in [-5.0, 0.0, 5.0] {
                painter.circle_filled(center + vec2(-6.0, y), 1.0, color);
                line((-2.5, y), (7.0, y));
            }
        }
        Icon::Done => {
            painter.circle_stroke(center, 7.0, stroke);
            line((-3.0, 0.0), (-1.0, 2.0));
            line((-1.0, 2.0), (3.5, -2.5));
        }
        Icon::Calendar => {
            outline(15.0, 14.0);
            line((-7.0, -2.5), (7.0, -2.5));
            line((-3.4, -8.0), (-3.4, -5.2));
            line((3.4, -8.0), (3.4, -5.2));
            painter.circle_filled(center + vec2(-2.0, 2.0), 1.1, color);
        }
        Icon::Gantt => {
            line((-7.0, -6.5), (-7.0, 6.5));
            line((-4.0, -4.5), (1.0, -4.5));
            line((-1.0, 0.0), (7.0, 0.0));
            line((-4.0, 4.5), (3.0, 4.5));
        }
        Icon::Memo => {
            outline(13.0, 15.0);
            line((-3.5, -2.5), (3.5, -2.5));
            line((-3.5, 0.5), (3.5, 0.5));
            line((-3.5, 3.5), (1.0, 3.5));
        }
        Icon::Chat => {
            painter.rect_stroke(
                Rect::from_center_size(center - vec2(0., 1.), vec2(16., 13.)),
                5,
                stroke,
                StrokeKind::Inside,
            );
            line((-4., 5.), (-5., 8.));
            line((-5., 8.), (-1., 5.));
            for x in [-4., 0., 4.] {
                painter.circle_filled(center + vec2(x, -1.), 0.9, color);
            }
        }
        Icon::Search => {
            painter.circle_stroke(center - vec2(1.5, 1.5), 4.5, stroke);
            line((2.0, 2.0), (6.0, 6.0));
        }
        Icon::Close => {
            line((-4.2, -4.2), (4.2, 4.2));
            line((4.2, -4.2), (-4.2, 4.2));
        }
        Icon::Plus => {
            line((-5.0, 0.0), (5.0, 0.0));
            line((0.0, -5.0), (0.0, 5.0));
        }
        Icon::Appearance => {
            painter.circle_stroke(center, 7.5, stroke);
            for (x, y) in [(-4., 0.), (0., -4.), (4., 0.)] {
                painter.circle_filled(center + vec2(x, y), 1.35, color);
            }
            line((-2., 4.), (2., 4.));
        }
        Icon::Info => {
            painter.circle_stroke(center, 7.5, stroke);
            painter.circle_filled(center + vec2(0., -3.5), 1.1, color);
            line((-1.5, -0.5), (0., -0.5));
            line((0., -0.5), (0., 4.));
            line((-1.5, 4.), (1.5, 4.));
        }
        Icon::Help => {
            painter.circle_stroke(center, 7.5, stroke);
            painter.text(
                center,
                Align2::CENTER_CENTER,
                "?",
                FontId::proportional(11.0),
                color,
            );
        }
    }
}

pub(super) fn arc(painter: &Painter, c: Pos2, radius: f32, fraction: f32, stroke: Stroke) {
    if fraction <= 0. {
        return;
    }
    let steps = (fraction * radius * 1.8).ceil().max(2.) as usize;
    let points = (0..=steps)
        .map(|i| {
            let angle = std::f32::consts::TAU * (fraction * i as f32 / steps as f32 - 0.25);
            c + vec2(angle.cos(), angle.sin()) * radius
        })
        .collect::<Vec<_>>();
    for point in [points[0], points[steps]] {
        painter.circle_filled(point, stroke.width * 0.5, stroke.color);
    }
    painter.add(egui::Shape::line(points, stroke));
}

pub(super) fn segment(ui: &mut Ui, icon: Icon, title: &str, active: bool) -> bool {
    let (r, response) = ui.allocate_exact_size(vec2(78., 34.), Sense::click());
    let p = palette();
    let hover = transition(ui.ctx(), response.id.with("hover"), response.hovered());
    let selected = transition(ui.ctx(), response.id.with("active"), active);
    if selected > 0. || hover > 0. {
        ui.painter().rect_filled(
            r,
            9,
            p.side
                .lerp_to_gamma(p.selected, selected)
                .gamma_multiply(hover.max(selected)),
        );
    }
    focus_ring(ui, &response, r, 9);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, active, title)
    });
    let c = p.muted.lerp_to_gamma(p.accent, selected);
    paint_icon(ui.painter(), icon, r.left_center() + vec2(19., 0.), c);
    ui.painter().text(
        r.left_center() + vec2(35., 0.),
        Align2::LEFT_CENTER,
        title,
        FontId::proportional(14.),
        c,
    );
    response.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

pub(super) fn dialog_title(ui: &mut Ui, icon: Icon, title: &str) -> bool {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(33., 33.), Sense::hover());
        ui.painter().rect_filled(r, 10, palette().selected);
        paint_icon(ui.painter(), icon, r.center(), palette().accent);
        ui.label(heading(title, 20.));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            icon_button(ui, Icon::Close, "关闭 · Esc").clicked()
        })
        .inner
    })
    .inner
}
