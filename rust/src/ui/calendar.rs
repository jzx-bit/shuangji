use crate::ui::palette;
use std::collections::BTreeMap;

use chrono::{Datelike, Days, Months, NaiveDate};
use eframe::egui::{
    Align, Align2, CursorIcon, FontId, Layout, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2,
};

use super::{Destination, drag};
use crate::store::Task;

mod week;
pub(super) use week::{CalendarAction, WeekAgenda};

pub(super) const WEEKDAYS: [&str; 7] = ["一", "二", "三", "四", "五", "六", "日"];

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(super) enum CalendarView {
    #[default]
    Month,
    Week,
    Day,
}

#[derive(Default)]
pub(super) struct CalendarTasks {
    days: BTreeMap<NaiveDate, Vec<usize>>,
}

impl CalendarTasks {
    pub fn index(tasks: &[Task]) -> Self {
        let mut calendar = Self::default();
        for (position, task) in tasks.iter().enumerate() {
            if let Some(day) = task.due_day().and_then(parse_day) {
                calendar.days.entry(day).or_default().push(position);
            }
        }
        for positions in calendar.days.values_mut() {
            positions.sort_by(|&left, &right| {
                let left = &tasks[left];
                let right = &tasks[right];
                left.completed()
                    .cmp(&right.completed())
                    .then_with(|| left.fields.due.cmp(&right.fields.due))
                    .then_with(|| left.fields.priority.cmp(&right.fields.priority))
                    .then_with(|| right.id.cmp(&left.id))
            });
        }
        calendar
    }

    pub fn on(&self, day: NaiveDate) -> &[usize] {
        self.days.get(&day).map_or(&[], Vec::as_slice)
    }

    pub fn visible(&self, day: NaiveDate, tasks: &[Task], hide_done: bool) -> &[usize] {
        let rows = self.on(day);
        // The index orders open tasks before completed ones.
        if hide_done {
            &rows[..rows.partition_point(|&i| !tasks[i].completed())]
        } else {
            rows
        }
    }

    pub fn next_open_day(&self, today: NaiveDate, tasks: &[Task]) -> Option<NaiveDate> {
        self.days
            .range(today.succ_opt()?..)
            .find_map(|(&day, rows)| rows.iter().any(|&i| !tasks[i].completed()).then_some(day))
    }
}

#[derive(Clone, Copy)]
pub(super) enum MonthContent<'a> {
    Picker,
    Overview(&'a CalendarTasks),
    Schedule(&'a CalendarTasks, &'a [Task]),
}

pub(super) struct Calendar {
    selected: NaiveDate,
    pub hide_done: bool,
    action: Option<CalendarAction>,
}

impl Calendar {
    pub fn new(selected: NaiveDate) -> Self {
        Self {
            selected,
            hide_done: false,
            action: None,
        }
    }

    pub fn take_action(&mut self) -> Option<CalendarAction> {
        self.action.take()
    }

    pub fn selected(&self) -> NaiveDate {
        self.selected
    }

    pub fn select(&mut self, day: NaiveDate) {
        self.selected = day;
    }

    pub fn navigate(&mut self, view: CalendarView, forward: bool) {
        let next = match (view, forward) {
            (CalendarView::Day, true) => self.selected.succ_opt(),
            (CalendarView::Day, false) => self.selected.pred_opt(),
            (CalendarView::Month, true) => self.selected.checked_add_months(Months::new(1)),
            (CalendarView::Month, false) => self.selected.checked_sub_months(Months::new(1)),
            (CalendarView::Week, true) => self.selected.checked_add_days(Days::new(7)),
            (CalendarView::Week, false) => self.selected.checked_sub_days(Days::new(7)),
        };
        if let Some(day) = next {
            self.selected = day;
        }
    }

    fn navigation(&mut self, ui: &mut Ui, today: NaiveDate, view: CalendarView) {
        let title = match view {
            CalendarView::Month => format!("{}年{}月", self.selected.year(), self.selected.month()),
            CalendarView::Week => week_title(self.selected),
            CalendarView::Day => self.selected.format("%Y年%-m月%-d日").to_string(),
        };
        let (previous, next) = match view {
            CalendarView::Month => ("上个月", "下个月"),
            CalendarView::Week => ("上一周", "下一周"),
            CalendarView::Day => ("前一天", "后一天"),
        };
        ui.horizontal(|ui| {
            let title_width = (ui.available_width() - 134.0).max(40.0);
            let (rect, response) = ui.allocate_exact_size(vec2(title_width, 29.0), Sense::hover());
            super::style::bold_line(ui.painter(), rect, &title, 17.0, palette().ink);
            response.on_hover_text(title);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("›").on_hover_text(next).clicked() {
                    self.navigate(view, true);
                }
                if ui.button("今天").on_hover_text("回到今天").clicked() {
                    self.selected = today;
                }
                if ui.button("‹").on_hover_text(previous).clicked() {
                    self.navigate(view, false);
                }
            });
        });
        ui.add_space(7.0);
    }

    pub fn show_day(
        &mut self,
        ui: &mut Ui,
        today: NaiveDate,
        index: &CalendarTasks,
        tasks: &[Task],
    ) -> bool {
        self.navigation(ui, today, CalendarView::Day);
        let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), 62.), Sense::hover());
        let width = area.width() / 7.;
        let mut new = false;
        for (i, day) in week_days(self.selected).into_iter().enumerate() {
            let cell = Rect::from_min_size(area.min + vec2(i as f32 * width, 0.), vec2(width, 62.))
                .shrink2(vec2(2., 0.));
            let r = ui
                .interact(cell, ui.id().with(("day", day)), Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand);
            drag::target(ui, cell, Destination::Date(day));
            let selected = day == self.selected;
            r.widget_info(|| {
                eframe::egui::WidgetInfo::selected(
                    eframe::egui::WidgetType::SelectableLabel,
                    true,
                    selected,
                    day,
                )
            });
            if selected || r.hovered() {
                ui.painter().rect_filled(
                    cell,
                    8,
                    if selected {
                        palette().selected
                    } else {
                        palette().side
                    },
                );
            }
            super::style::focus_ring(ui, &r, cell, 9);
            let colour = if day == today || selected {
                palette().accent
            } else {
                palette().ink
            };
            let heading = if day == today {
                "今天".to_owned()
            } else {
                format!("周{}", WEEKDAYS[i])
            };
            ui.painter().text(
                cell.center_top() + vec2(0., 12.),
                Align2::CENTER_CENTER,
                heading,
                FontId::proportional(11.5),
                colour,
            );
            ui.painter().text(
                cell.center() + vec2(0., 2.),
                Align2::CENTER_CENTER,
                day.day(),
                super::style::heading_font(18.),
                colour,
            );
            let count = index.visible(day, tasks, self.hide_done).len();
            if count > 0 {
                ui.painter().text(
                    cell.center_bottom() - vec2(0., 9.),
                    Align2::CENTER_CENTER,
                    format!("{count} 项"),
                    FontId::proportional(10.),
                    palette().muted,
                );
            }
            if r.clicked() || r.double_clicked() {
                self.select(day);
                new = r.double_clicked();
            }
        }
        new
    }

    pub fn show_month(
        &mut self,
        ui: &mut Ui,
        today: NaiveDate,
        content: MonthContent<'_>,
    ) -> Option<NaiveDate> {
        self.action = None;
        self.navigation(ui, today, CalendarView::Month);

        let (start, weeks) = month_grid(self.selected);
        let full = matches!(content, MonthContent::Schedule(..));
        let row_height = if full {
            (ui.available_height() * 0.59 / weeks as f32).clamp(43.0, 102.0)
        } else {
            if matches!(content, MonthContent::Overview(_))
                && ui.ctx().content_rect().height() > 735.
            {
                38.
            } else {
                33.
            }
        };
        let heading_height = 25.0;
        let (area, _) = ui.allocate_exact_size(
            vec2(
                ui.available_width(),
                heading_height + weeks as f32 * row_height,
            ),
            Sense::hover(),
        );
        let day_width = area.width() / 7.0;
        for (column, weekday) in WEEKDAYS.iter().enumerate() {
            ui.painter().text(
                pos2(
                    area.left() + (column as f32 + 0.5) * day_width,
                    area.top() + 9.0,
                ),
                Align2::CENTER_CENTER,
                if full {
                    format!("周{weekday}")
                } else {
                    weekday.to_string()
                },
                FontId::proportional(12.0),
                palette().muted,
            );
        }

        let month = self.selected.month();
        let mut picked = None;
        for index in 0..weeks * 7 {
            let Some(day) = start.checked_add_days(Days::new(index as u64)) else {
                break;
            };
            let origin = pos2(
                area.left() + (index % 7) as f32 * day_width,
                area.top() + heading_height + (index / 7) as f32 * row_height,
            );
            let cell = Rect::from_min_size(origin, vec2(day_width, row_height)).shrink(2.0);
            let response = ui
                .interact(cell, ui.id().with(day), Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand);
            if !matches!(content, MonthContent::Picker) {
                drag::target(ui, cell, Destination::Date(day));
            }
            let selected = self.selected == day;
            response.widget_info(|| {
                eframe::egui::WidgetInfo::selected(
                    eframe::egui::WidgetType::SelectableLabel,
                    true,
                    selected,
                    day,
                )
            });
            let current = day.month() == month;
            let dot_day = selected && !full;
            let day_ink = if dot_day {
                palette().on_accent
            } else if selected || day == today {
                palette().accent
            } else if current {
                palette().ink
            } else {
                palette().muted
            };
            let painter = ui.painter().with_clip_rect(cell);
            if dot_day {
                painter.circle_filled(
                    cell.center(),
                    cell.width().min(cell.height()) * 0.49,
                    palette().accent,
                );
            } else if selected || response.hovered() {
                painter.rect_filled(
                    cell,
                    6,
                    if selected {
                        palette().selected
                    } else {
                        palette().side
                    },
                );
            } else if full && (!current || day.weekday().number_from_monday() > 5) {
                painter.rect_filled(cell, 6, palette().canvas);
            }
            if full || response.has_focus() {
                painter.rect_stroke(
                    cell,
                    6,
                    Stroke::new(
                        1.0,
                        if selected {
                            palette().accent
                        } else {
                            palette().border
                        },
                    ),
                    StrokeKind::Inside,
                );
            }
            let (position, align) = if full {
                (cell.left_top() + vec2(8.0, 7.0), Align2::LEFT_TOP)
            } else {
                (cell.center(), Align2::CENTER_CENTER)
            };
            painter.text(
                position,
                align,
                day.day(),
                FontId::proportional(13.0),
                day_ink,
            );

            match content {
                MonthContent::Overview(index) if !index.on(day).is_empty() => {
                    painter.circle_filled(
                        cell.center_bottom() - vec2(0., 4.),
                        1.8,
                        if dot_day {
                            palette().on_accent
                        } else {
                            palette().accent
                        },
                    );
                }
                MonthContent::Schedule(index, tasks) => {
                    let entries = index.visible(day, tasks, self.hide_done);
                    let line_h = if row_height >= 62. { 19. } else { 16. };
                    let visible = ((cell.height() - 23.) / line_h).floor().max(1.) as usize;
                    if entries.len() > visible {
                        let badge = Rect::from_center_size(
                            cell.right_top() + vec2(-17., 11.),
                            vec2(32., 20.),
                        );
                        let more = ui
                            .interact(badge, ui.id().with(("more_tasks", day)), Sense::click())
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .on_hover_text(format!("查看当天全部 {} 项任务", entries.len()));
                        if more.hovered() {
                            painter.rect_filled(badge, 5, palette().selected);
                        }
                        painter.text(
                            badge.center(),
                            Align2::CENTER_CENTER,
                            format!("+{}", entries.len() - visible),
                            FontId::proportional(11.5),
                            palette().accent,
                        );
                        if more.clicked() {
                            picked = Some(day);
                            self.action = Some(CalendarAction::Day);
                        }
                    }
                    for (line, &i) in entries.iter().take(visible).enumerate() {
                        let task = &tasks[i];
                        let color = if task.completed() || !current {
                            palette().muted
                        } else {
                            palette().project_colors[task
                                .fields
                                .project_id
                                .rem_euclid(palette().project_colors.len() as i64)
                                as usize]
                        };
                        let strip = Rect::from_min_size(
                            cell.left_top() + vec2(4., 22. + line as f32 * line_h),
                            vec2(cell.width() - 8., line_h - 1.),
                        );
                        let item = ui
                            .interact(
                                strip,
                                ui.id().with(("month_item", task.id)),
                                Sense::click_and_drag(),
                            )
                            .on_hover_cursor(CursorIcon::Grab);
                        item.widget_info(|| {
                            eframe::egui::WidgetInfo::labeled(
                                eframe::egui::WidgetType::Button,
                                true,
                                &task.fields.title,
                            )
                        });
                        super::style::focus_ring(ui, &item, strip, 4);
                        drag::source(&item, task, strip);
                        let mut painter = painter.clone();
                        if drag::lifted(ui.ctx(), task.id) {
                            painter.set_opacity(0.28);
                        }
                        drag::shortcuts(&item, task);
                        if item.clicked() {
                            self.action = Some(CalendarAction::Task(super::RowAction::Open(i)));
                            picked = Some(day);
                        }
                        painter.rect_filled(
                            strip,
                            3,
                            color.gamma_multiply(if item.hovered() { 0.24 } else { 0.13 }),
                        );
                        painter.rect_filled(
                            Rect::from_min_size(strip.min, vec2(2., line_h - 1.)),
                            1,
                            color,
                        );
                        let title = task.fields.title.lines().next().unwrap_or_default();
                        let time = task.fields.due.as_deref().and_then(|d| d.get(11..16));
                        let label = if let Some(time) = time {
                            format!("{time}  {title}")
                        } else {
                            title.to_owned()
                        };
                        super::style::paint_line(
                            &painter,
                            strip.shrink2(vec2(4., 0.)),
                            &label,
                            if line_h > 16. { 12. } else { 11. },
                            color,
                        );
                        item.on_hover_text(label);
                    }
                }
                _ => {}
            }
            if full && response.double_clicked() && self.action.is_none() {
                self.action = Some(CalendarAction::NewTask);
                picked = Some(day);
            } else if response.clicked() {
                picked = Some(day);
            }
        }
        if let Some(date) = picked {
            self.selected = date;
        }
        picked
    }
}

fn week_days(day: NaiveDate) -> [NaiveDate; 7] {
    let offset = day.weekday().num_days_from_monday() as u64;
    let monday = day.checked_sub_days(Days::new(offset)).unwrap_or(day);
    std::array::from_fn(|index| {
        monday
            .checked_add_days(Days::new(index as u64))
            .unwrap_or(day)
    })
}

fn week_title(day: NaiveDate) -> String {
    let [first, _, _, _, _, _, last] = week_days(day);
    if first.year() == last.year() {
        format!(
            "{}年{}月{}日 – {}月{}日",
            first.year(),
            first.month(),
            first.day(),
            last.month(),
            last.day()
        )
    } else {
        format!(
            "{}年{}月{}日 – {}年{}月{}日",
            first.year(),
            first.month(),
            first.day(),
            last.year(),
            last.month(),
            last.day()
        )
    }
}

pub(super) fn parse_day(value: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(value.get(..10)?, "%Y-%m-%d").ok()
}

fn month_grid(date: NaiveDate) -> (NaiveDate, usize) {
    let first = date.with_day(1).expect("every month has a first day");
    let offset = first.weekday().num_days_from_monday();
    let start = first
        .checked_sub_days(Days::new(u64::from(offset)))
        .unwrap_or(first);
    let weeks = (offset + u32::from(date.num_days_in_month())).div_ceil(7) as usize;
    (start, weeks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn day_navigation_crosses_year_and_keeps_filtered_dates() {
        let mut c = Calendar::new(parse_day("2026-12-31").unwrap());
        c.navigate(CalendarView::Day, true);
        assert_eq!(c.selected(), parse_day("2027-01-01").unwrap());
        c.navigate(CalendarView::Day, false);
        assert_eq!(c.selected(), parse_day("2026-12-31").unwrap());
    }

    #[test]
    fn grid_covers_leap_day_and_months_with_six_weeks() {
        let (start, weeks) = month_grid(parse_day("2028-02-29").unwrap());
        assert_eq!(start, parse_day("2028-01-31").unwrap());
        assert_eq!(weeks, 5);
        let (start, weeks) = month_grid(parse_day("2027-08-01").unwrap());
        assert_eq!(start, parse_day("2027-07-26").unwrap());
        assert_eq!(weeks, 6);
    }

    #[test]
    fn week_starts_on_monday_and_can_cross_year_end() {
        let january = parse_day("2027-01-01").unwrap();
        let week = week_days(january);
        assert_eq!(week[0], parse_day("2026-12-28").unwrap());
        assert_eq!(week[6], parse_day("2027-01-03").unwrap());
        assert_eq!(week_title(january), "2026年12月28日 – 2027年1月3日");

        let mut calendar = Calendar::new(january);
        calendar.navigate(CalendarView::Week, true);
        assert_eq!(calendar.selected(), parse_day("2027-01-08").unwrap());
        calendar.navigate(CalendarView::Week, false);
        assert_eq!(calendar.selected(), january);
    }
}
