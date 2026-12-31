use crate::ui::{palette, style};
use chrono::{Datelike, NaiveDate};
use eframe::egui::{
    Align2, CursorIcon, FontId, Rect, RichText, ScrollArea, Sense, Stroke, Ui, pos2,
    text::LayoutJob, vec2,
};

use super::{Calendar, CalendarTasks, CalendarView, WEEKDAYS, week_days};
use crate::{
    store::Task,
    ui::{Destination, RowAction, drag, draw_check},
};

pub(in crate::ui) enum CalendarAction {
    Task(RowAction),
    NewTask,
    Day,
}

pub(in crate::ui) struct WeekAgenda<'a> {
    pub index: &'a CalendarTasks,
    pub tasks: &'a [Task],
    pub edited_task: Option<i64>,
    pub editable: bool,
}

impl Calendar {
    pub(in crate::ui) fn show_week(
        &mut self,
        ui: &mut Ui,
        today: NaiveDate,
        agenda: WeekAgenda<'_>,
    ) -> Option<CalendarAction> {
        self.navigation(ui, today, CalendarView::Week);
        let days = week_days(self.selected());
        if ui.available_width() < 525.0 {
            return self.week_list(ui, today, days, &agenda);
        }

        let (header, _) = ui.allocate_exact_size(vec2(ui.available_width(), 52.), Sense::hover());
        let column_width = header.width() / 7.0;
        let mut action = None;
        for (column, day) in days.into_iter().enumerate() {
            let rect = column_rect(header, column, column_width);
            if let Some(event) = self.week_day_header(ui, rect, day, today, &agenda, true) {
                action = Some(event);
            }
        }
        let row_count = days
            .iter()
            .map(|&day| {
                agenda
                    .index
                    .visible(day, agenda.tasks, self.hide_done)
                    .len()
            })
            .max()
            .unwrap_or(0);
        if row_count == 0 {
            ui.add_space(12.0);
            ui.label(RichText::new("本周没有到期任务").color(palette().muted));
            return action;
        }
        let bottom = (header.bottom() + ui.available_height() - 6.0).min(ui.clip_rect().bottom());
        if drag::dragging(ui.ctx()) {
            for (column, day) in days.into_iter().enumerate() {
                let mut zone = column_rect(header, column, column_width);
                zone.max.y = bottom;
                drag::target(ui, zone, Destination::Date(day));
            }
        }
        if bottom > header.bottom() + 6.0 {
            for column in 1..7 {
                ui.painter().vline(
                    header.left() + column as f32 * column_width,
                    (header.bottom() + 5.0)..=bottom,
                    Stroke::new(1.0, palette().border),
                );
            }
        }
        ScrollArea::vertical()
            .id_salt(("week_columns", days[0]))
            .auto_shrink([false, false])
            .show_rows(ui, 55., row_count, |ui, visible| {
                for row in visible {
                    let (area, _) =
                        ui.allocate_exact_size(vec2(header.width(), 55.), Sense::hover());
                    for (column, day) in days.into_iter().enumerate() {
                        let Some(&position) = agenda
                            .index
                            .visible(day, agenda.tasks, self.hide_done)
                            .get(row)
                        else {
                            continue;
                        };
                        let rect = column_rect(area, column, column_width);
                        if let Some(event) = week_task(ui, rect, &agenda, position) {
                            self.select(day);
                            action = Some(CalendarAction::Task(event));
                        }
                    }
                }
            });
        action
    }

    fn week_list(
        &mut self,
        ui: &mut Ui,
        today: NaiveDate,
        days: [NaiveDate; 7],
        agenda: &WeekAgenda<'_>,
    ) -> Option<CalendarAction> {
        let rows: Vec<_> = days
            .into_iter()
            .flat_map(|day| {
                std::iter::once((day, None)).chain(
                    agenda
                        .index
                        .visible(day, agenda.tasks, self.hide_done)
                        .iter()
                        .map(move |&position| (day, Some(position))),
                )
            })
            .collect();
        let mut action = None;
        ScrollArea::vertical()
            .id_salt(("week_agenda", days[0]))
            .auto_shrink([false, false])
            .show_rows(ui, 43.0, rows.len(), |ui, visible| {
                drag::scroll(ui);
                for &(day, position) in &rows[visible] {
                    let (rect, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 43.0), Sense::hover());
                    let rect = rect.shrink(2.0);
                    drag::target(ui, rect, Destination::Date(day));
                    if let Some(position) = position {
                        if let Some(event) = week_task(ui, rect, agenda, position) {
                            self.select(day);
                            action = Some(CalendarAction::Task(event));
                        }
                    } else if let Some(event) =
                        self.week_day_header(ui, rect, day, today, agenda, false)
                    {
                        action = Some(event);
                    }
                }
            });
        action
    }

    fn week_day_header(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        day: NaiveDate,
        today: NaiveDate,
        agenda: &WeekAgenda<'_>,
        column: bool,
    ) -> Option<CalendarAction> {
        let add_rect =
            Rect::from_center_size(pos2(rect.right() - 13.0, rect.center().y), vec2(23.0, 26.0));
        let day_rect = Rect::from_min_max(rect.min, pos2(add_rect.left(), rect.bottom()));
        let choose = ui
            .interact(day_rect, ui.id().with(("week_day", day)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        let add = ui
            .interact(add_rect, ui.id().with(("week_add", day)), Sense::click())
            .on_hover_text(format!("新建 {}月{}日的任务", day.month(), day.day()));
        let selected = day == self.selected();
        let painter = ui.painter().with_clip_rect(rect);
        painter.rect_filled(
            rect,
            7,
            if selected {
                palette().selected
            } else {
                palette().side
            },
        );
        let ink = if selected || day == today {
            palette().accent
        } else {
            palette().ink
        };
        let weekday = WEEKDAYS[day.weekday().num_days_from_monday() as usize];
        if column {
            painter.text(
                rect.left_top() + vec2(7.0, 5.0),
                Align2::LEFT_TOP,
                format!("周{weekday}"),
                FontId::proportional(11.0),
                palette().muted,
            );
            painter.text(
                rect.left_bottom() + vec2(7.0, -7.0),
                Align2::LEFT_BOTTOM,
                format!("{:02}/{:02}", day.month(), day.day()),
                style::heading_font(15.),
                ink,
            );
        } else {
            painter.text(
                rect.left_center() + vec2(9.0, 0.0),
                Align2::LEFT_CENTER,
                format!("{}月{}日 · 周{weekday}", day.month(), day.day()),
                FontId::proportional(14.0),
                ink,
            );
        }
        if agenda.editable {
            painter.text(
                add_rect.center(),
                Align2::CENTER_CENTER,
                "+",
                FontId::proportional(17.0),
                if add.hovered() {
                    palette().accent
                } else {
                    palette().muted
                },
            );
        }
        if agenda.editable && add.clicked() {
            self.select(day);
            return Some(CalendarAction::NewTask);
        }
        if choose.double_clicked() {
            self.select(day);
            return Some(CalendarAction::Day);
        }
        if choose.clicked() {
            self.select(day);
        }
        None
    }
}

fn column_rect(row: Rect, column: usize, width: f32) -> Rect {
    Rect::from_min_size(
        row.left_top() + vec2(column as f32 * width, 0.0),
        vec2(width, row.height()),
    )
    .shrink2(vec2(3.0, 1.5))
}

fn week_task(
    ui: &mut Ui,
    rect: Rect,
    agenda: &WeekAgenda<'_>,
    position: usize,
) -> Option<RowAction> {
    let task = &agenda.tasks[position];
    let button = Rect::from_center_size(
        pos2(rect.left() + 12.0, rect.top() + 14.0),
        vec2(22.0, 22.0),
    );
    let body = Rect::from_min_max(pos2(button.right(), rect.top()), rect.max);
    let open = ui
        .interact(
            body,
            ui.id().with(("week_open", task.id)),
            Sense::click_and_drag(),
        )
        .on_hover_cursor(CursorIcon::Grab)
        .on_hover_text(&task.fields.title);
    if agenda.editable {
        drag::source(&open, task, rect);
        drag::shortcuts(&open, task);
    }
    let toggle = ui
        .interact(
            button,
            ui.id().with(("week_complete", task.id)),
            Sense::click(),
        )
        .on_hover_text(if task.completed() {
            "重新打开任务"
        } else {
            "完成任务"
        });
    let mut painter = ui.painter().with_clip_rect(rect);
    if drag::lifted(ui.ctx(), task.id) {
        painter.set_opacity(0.28);
    }
    let selected = agenda.edited_task == Some(task.id);
    let tone = style::project_color(task.fields.project_id);
    painter.rect_filled(
        rect,
        6,
        if selected || open.hovered() {
            palette().selected
        } else if task.completed() {
            palette().soft
        } else {
            palette().surface.lerp_to_gamma(tone, 0.105)
        },
    );
    if !task.completed() {
        painter.rect_filled(
            Rect::from_min_max(rect.min + vec2(0., 4.), rect.left_bottom() + vec2(3., -4.)),
            2,
            tone,
        );
    }
    style::focus_ring(ui, &open, rect, 7);
    style::focus_ring(ui, &toggle, button, 7);
    open.widget_info(|| {
        eframe::egui::WidgetInfo::labeled(
            eframe::egui::WidgetType::Button,
            agenda.editable,
            &task.fields.title,
        )
    });
    toggle.widget_info(|| {
        eframe::egui::WidgetInfo::selected(
            eframe::egui::WidgetType::Checkbox,
            agenda.editable,
            task.completed(),
            &task.fields.title,
        )
    });
    let completed = task.completed();
    painter.circle_filled(
        button.center(),
        6.0,
        if completed {
            palette().accent
        } else {
            palette().surface
        },
    );
    painter.circle_stroke(
        button.center(),
        6.0,
        Stroke::new(
            1.0,
            if completed || toggle.hovered() {
                palette().accent
            } else {
                palette().muted
            },
        ),
    );
    if completed {
        draw_check(&painter, button.center(), palette().on_accent, 0.54);
    }

    let color = if completed {
        palette().muted
    } else {
        palette().ink
    };
    let title = task.fields.title.lines().next().unwrap_or_default();
    let mut layout =
        LayoutJob::simple_singleline(title.to_owned(), FontId::proportional(12.0), color);
    layout.wrap.max_width = (body.width() - 6.0).max(0.0);
    layout.wrap.max_rows = 1;
    let title = ui.fonts_mut(|fonts| fonts.layout_job(layout));
    painter.galley(body.left_top() + vec2(1.0, 6.0), title, color);
    let time = task
        .fields
        .due
        .as_deref()
        .and_then(|due| due.get(11..16))
        .unwrap_or("全天");
    let dot = palette().project_colors[task
        .fields
        .project_id
        .rem_euclid(palette().project_colors.len() as i64)
        as usize];
    let meta = rect.left_bottom() + vec2(12.0, -10.0);
    painter.circle_filled(meta, 2.5, if completed { palette().muted } else { dot });
    painter.text(
        meta + vec2(7.0, 0.0),
        Align2::LEFT_CENTER,
        time,
        FontId::proportional(12.),
        palette().muted,
    );

    if agenda.editable && toggle.clicked() {
        Some(RowAction::Toggle(position))
    } else if agenda.editable && open.clicked() {
        Some(RowAction::Open(position))
    } else {
        None
    }
}
