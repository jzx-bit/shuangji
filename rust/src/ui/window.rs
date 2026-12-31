use super::*;
use egui::{CursorIcon, PointerButton, ResizeDirection, ViewportCommand};

const HEIGHT: f32 = 32.;
const BUTTON: f32 = 42.;
const EDGE: f32 = 5.;

pub(super) fn title_bar(ctx: &Context) -> impl FnOnce() + '_ {
    let maximized = ctx.input(|i| i.viewport().maximized == Some(true));
    if !maximized {
        // Let the window manager reserve space for the dock on small screens.
        if ctx.cumulative_frame_nr() == 0
            && ctx.input(|i| {
                i.viewport().monitor_size.is_some_and(|m| {
                    let size = i.content_rect().size();
                    size.x >= m.x || size.y >= m.y
                })
            })
        {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(true));
        }
        resize(ctx);
    }

    let bar = egui::TopBottomPanel::top("window_controls")
        .exact_height(HEIGHT)
        .show_separator_line(false)
        .frame(Frame::NONE)
        .show(ctx, |ui| {
            let rect = ui.max_rect();
            let background = ui.painter().add(egui::Shape::Noop);
            let mut grab = rect;
            grab.max.x -= BUTTON * 3.;
            if !maximized {
                grab.min.y += EDGE;
            }
            let drag = ui.interact(grab, ui.id().with("move"), Sense::click_and_drag());
            if drag.double_clicked() {
                ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
            } else if drag.drag_started_by(PointerButton::Primary) {
                ctx.send_viewport_cmd(ViewportCommand::StartDrag);
            }
            controls(ui, rect, maximized);
            (ui.painter().clone(), background, rect)
        });

    // Only after the side panels are laid out do we know where their colors meet.
    move || {
        let (painter, background, mut rect) = bar.inner;
        let end = rect.right();
        rect.max.x = ctx.available_rect().right();
        let panel = Rect::from_min_max(rect.right_top(), pos2(end, rect.bottom()));
        painter.set(
            background,
            egui::Shape::Vec(vec![
                egui::Shape::rect_filled(rect, 0, palette().page()),
                egui::Shape::rect_filled(panel, 0, palette().panel()),
            ]),
        );
        if rect.right() < ctx.content_rect().right() {
            painter.vline(
                rect.right(),
                rect.y_range(),
                Stroke::new(1., palette().border),
            );
        }
    }
}

fn controls(ui: &mut Ui, bar: Rect, maximized: bool) {
    use ViewportCommand::{Close, Maximized, Minimized};
    let p = palette();
    let painter = ui.painter();
    for (i, (label, command)) in [
        ("关闭", Close),
        (
            if maximized { "还原" } else { "最大化" },
            Maximized(!maximized),
        ),
        ("最小化", Minimized(true)),
    ]
    .into_iter()
    .enumerate()
    {
        let area = Rect::from_min_size(
            bar.right_top() - vec2((i + 1) as f32 * BUTTON, 0.),
            vec2(BUTTON, HEIGHT),
        );
        let hit = if maximized {
            area
        } else {
            area.intersect(ui.ctx().content_rect().shrink(EDGE))
        };
        let response = ui
            .interact(hit, ui.id().with(i), Sense::click())
            .on_hover_text(label);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
        let color = if response.hovered() {
            let (bg, fg) = if command == Close {
                (p.danger_bg, p.danger)
            } else {
                (p.side, p.ink)
            };
            painter.rect_filled(area.shrink(2.), 5, bg);
            fg
        } else {
            p.muted
        };
        let c = area.center();
        let stroke = Stroke::new(1.25, color);
        match command {
            Close => paint_icon(painter, Icon::Close, c, color),
            Minimized(_) => {
                painter.line_segment([c - vec2(5., 0.), c + vec2(5., 0.)], stroke);
            }
            Maximized(_) => {
                let mut square = Rect::from_center_size(c, vec2(10., 10.));
                if maximized {
                    let back = square.translate(vec2(1.5, -1.5));
                    square = square.translate(vec2(-1.5, 1.5));
                    painter.add(egui::Shape::line(
                        vec![
                            pos2(back.left(), square.top()),
                            back.left_top(),
                            back.right_top(),
                            back.right_bottom(),
                            pos2(square.right(), back.bottom()),
                        ],
                        stroke,
                    ));
                }
                painter.rect_stroke(square, 1, stroke, egui::StrokeKind::Inside);
            }
            _ => unreachable!(),
        }
        if response.clicked() {
            ui.ctx().send_viewport_cmd(command);
        }
    }
}

fn resize(ctx: &Context) {
    let Some(point) = ctx.pointer_hover_pos() else {
        return;
    };
    let Some((dir, cursor)) = edge_at(ctx.content_rect(), point) else {
        return;
    };
    ctx.set_cursor_icon(cursor);
    if ctx.input(|i| i.pointer.primary_pressed()) {
        ctx.send_viewport_cmd(ViewportCommand::BeginResize(dir));
    }
}

fn edge_at(rect: Rect, point: egui::Pos2) -> Option<(ResizeDirection, CursorIcon)> {
    if rect.shrink(EDGE).contains(point) || !rect.contains(point) {
        return None;
    }
    use ResizeDirection::*;
    Some(
        match (
            point.x < rect.left() + 10.,
            point.x > rect.right() - 10.,
            point.y < rect.top() + 10.,
            point.y > rect.bottom() - 10.,
        ) {
            (true, _, true, _) => (NorthWest, CursorIcon::ResizeNwSe),
            (true, _, _, true) => (SouthWest, CursorIcon::ResizeNeSw),
            (_, true, true, _) => (NorthEast, CursorIcon::ResizeNeSw),
            (_, true, _, true) => (SouthEast, CursorIcon::ResizeNwSe),
            (true, _, _, _) => (West, CursorIcon::ResizeHorizontal),
            (_, true, _, _) => (East, CursorIcon::ResizeHorizontal),
            (_, _, true, _) => (North, CursorIcon::ResizeVertical),
            _ => (South, CursorIcon::ResizeVertical),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ResizeDirection::*;

    #[test]
    fn only_the_outer_edges_start_a_resize() {
        let rect = Rect::from_min_size(pos2(0., 0.), vec2(1520., 960.));
        for (position, direction) in [
            (rect.left_top(), NorthWest),
            (rect.center_top(), North),
            (rect.right_top(), NorthEast),
            (rect.right_center(), East),
            (rect.right_bottom(), SouthEast),
            (rect.center_bottom(), South),
            (rect.left_bottom(), SouthWest),
            (rect.left_center(), West),
        ] {
            assert_eq!(edge_at(rect, position).unwrap().0, direction);
        }
        assert_eq!(
            edge_at(rect, rect.right_top() + vec2(-BUTTON / 2., HEIGHT / 2.)),
            None
        );
        assert_eq!(
            edge_at(rect, rect.center_top() + vec2(0., HEIGHT / 2.)),
            None
        );
    }
}
