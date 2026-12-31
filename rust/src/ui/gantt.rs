use crate::ui::palette;
use std::collections::{BTreeMap, HashSet};

use chrono::{Datelike, Days, NaiveDate};
use eframe::egui::{
    self, Align, Align2, Color32, CursorIcon, FontId, Key, Layout, Modifiers, PointerButton, Rect,
    RichText, ScrollArea, Sense, Shape, Stroke, StrokeKind, Ui, pos2, text::LayoutJob, vec2,
};

use super::style::{self, project_color};
use super::{Destination, drag};
use super::{RowAction, calendar::parse_day, project_label};
use crate::{
    store::{Snapshot, Task},
    worker::ScheduleEdit,
};

const PROJECT_WIDTH: f32 = 205.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Schedule {
    start: NaiveDate,
    end: NaiveDate,
    milestone: bool,
}

impl Schedule {
    fn for_task(task: &Task) -> Option<Self> {
        let start = task.fields.start_date.as_deref().and_then(parse_day);
        let due = task.due_day().and_then(parse_day);
        match (start, due) {
            (Some(start), Some(end)) => Some(Self {
                start,
                end,
                milestone: false,
            }),
            (Some(day), None) | (None, Some(day)) => Some(Self {
                start: day,
                end: day,
                milestone: true,
            }),
            (None, None) => None,
        }
    }

    fn clipped(self, range: DateRange) -> Option<(i64, i64)> {
        let start = self.start.max(range.start);
        let end = self.end.min(range.end());
        (start <= end).then(|| (range.offset(start), range.offset(end) + 1))
    }

    fn label(self, compact: bool, has_start: bool) -> String {
        let format = if compact { "%m/%d" } else { "%Y-%m-%d" };
        if self.milestone {
            let kind = if has_start { "开始" } else { "截止" };
            format!("{kind} {}", self.start.format(format))
        } else {
            format!(
                "{} – {}",
                self.start.format(format),
                self.end.format(format)
            )
        }
    }

    fn adjusted(self, part: DragPart, days: i64) -> Self {
        let shift = |date: NaiveDate| {
            let amount = Days::new(days.unsigned_abs());
            (if days >= 0 {
                date.checked_add_days(amount)
            } else {
                date.checked_sub_days(amount)
            })
            .filter(|date| (0..=9999).contains(&date.year()))
        };
        let (start, end) = match part {
            DragPart::Whole => match (shift(self.start), shift(self.end)) {
                (Some(start), Some(end)) => (start, end),
                _ => (self.start, self.end),
            },
            DragPart::Create => {
                let day = shift(self.start).unwrap_or(self.start);
                (self.start.min(day), self.start.max(day))
            }
            DragPart::Start => (
                shift(self.start).unwrap_or(self.start).min(self.end),
                self.end,
            ),
            DragPart::End => (
                self.start,
                shift(self.end).unwrap_or(self.end).max(self.start),
            ),
        };
        Self { start, end, ..self }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DragPart {
    Whole,
    Create,
    Start,
    End,
}

#[derive(Clone, Copy)]
struct ScheduleDrag {
    task_id: i64,
    revision: i64,
    origin_x: f32,
    day_width: f32,
    part: DragPart,
    original: Schedule,
    preview: Schedule,
}

impl ScheduleDrag {
    fn update(&mut self, x: f32) {
        let days = ((x - self.origin_x) / self.day_width).round() as i64;
        self.preview = self.original.adjusted(self.part, days);
    }

    fn edit(self, task: &Task) -> Option<ScheduleEdit> {
        if self.part == DragPart::Create {
            return Some(ScheduleEdit {
                task_id: self.task_id,
                revision: self.revision,
                start_date: Some(self.preview.start.to_string()),
                due: Some(self.preview.end.to_string()),
            });
        }
        if self.preview == self.original {
            return None;
        }
        let start_date = task
            .fields
            .start_date
            .as_ref()
            .filter(|_| self.original.start != self.preview.start)
            .map(|_| self.preview.start.to_string());
        let due = task
            .fields
            .due
            .as_deref()
            .filter(|_| self.original.end != self.preview.end)
            .map(|due| format!("{}{}", self.preview.end, due.get(10..).unwrap_or_default()));
        Some(ScheduleEdit {
            task_id: self.task_id,
            revision: self.revision,
            start_date,
            due,
        })
    }
}

#[derive(Clone, Copy)]
struct DateRange {
    start: NaiveDate,
    days: u64,
}

impl DateRange {
    fn column(self, track: Rect, x: f32) -> u64 {
        let index = ((x - track.left()) / track.width() * self.days as f32).floor() as u64;
        index.min(self.days - 1)
    }

    fn end(self) -> NaiveDate {
        self.start
            .checked_add_days(Days::new(self.days - 1))
            .unwrap_or(NaiveDate::MAX)
    }

    fn offset(self, date: NaiveDate) -> i64 {
        (date - self.start).num_days()
    }

    fn date(self, column: u64) -> Option<NaiveDate> {
        self.start.checked_add_days(Days::new(column))
    }
}

#[derive(Clone, Copy)]
enum Line {
    Project(usize, usize),
    Task(usize, Option<Schedule>),
}

pub(super) struct Gantt {
    range: DateRange,
    project: Option<i64>,
    rows: Vec<Line>,
    collapsed: HashSet<i64>,
    hide_done: bool,
    drag: Option<ScheduleDrag>,
}

impl Gantt {
    pub fn new(today: NaiveDate) -> Self {
        Self {
            range: DateRange {
                start: monday(today),
                days: 28,
            },
            project: None,
            rows: Vec::new(),
            collapsed: HashSet::new(),
            hide_done: false,
            drag: None,
        }
    }

    pub fn shows_task(&self, task: &Task) -> bool {
        (!self.hide_done || !task.completed())
            && !self.collapsed.contains(&task.fields.project_id)
            && self.project.is_none_or(|id| id == task.fields.project_id)
    }

    pub fn selected_project(&self) -> Option<i64> {
        self.project
    }

    pub fn period_start(&self) -> NaiveDate {
        self.range.start
    }

    pub fn focus(&mut self, date: NaiveDate) {
        self.cancel_drag();
        self.range.start = monday(date);
    }

    pub fn cancel_drag(&mut self) {
        self.drag = None;
    }

    pub fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub fn reveal_schedule(&mut self, task: &Task) {
        if let Some(schedule) = Schedule::for_task(task)
            && schedule.clipped(self.range).is_none()
        {
            self.focus(if schedule.end < self.range.start {
                schedule.end
            } else {
                schedule.start
            });
        }
    }

    pub fn navigate(&mut self, forward: bool) {
        self.cancel_drag();
        let days = Days::new(self.range.days);
        let date = if forward {
            self.range.start.checked_add_days(days)
        } else {
            self.range.start.checked_sub_days(days)
        };
        if let Some(date) = date {
            self.range.start = date;
        }
    }

    pub fn cancel_stale_drag(&mut self, snapshot: &Snapshot) -> bool {
        if let Some(drag) = self.drag
            && !snapshot
                .tasks
                .iter()
                .any(|t| t.id == drag.task_id && t.revision == drag.revision)
        {
            self.cancel_drag();
            return true;
        }
        false
    }

    pub fn index(&mut self, snapshot: &Snapshot) {
        let mut groups = BTreeMap::<i64, Vec<_>>::new();
        for (index, task) in snapshot.tasks.iter().enumerate() {
            if self.hide_done && task.completed() {
                continue;
            }
            if self
                .project
                .is_none_or(|project| project == task.fields.project_id)
            {
                groups
                    .entry(task.fields.project_id)
                    .or_default()
                    .push((index, Schedule::for_task(task)));
            }
        }
        self.rows.clear();
        for (position, project) in snapshot.projects.iter().enumerate() {
            let Some(mut tasks) = groups.remove(&project.id) else {
                continue;
            };
            tasks.sort_by_key(|&(index, schedule)| {
                (
                    schedule.is_none(),
                    schedule.map(|schedule| schedule.start),
                    snapshot.tasks[index].fields.priority,
                    snapshot.tasks[index].id,
                )
            });
            self.rows.push(Line::Project(position, tasks.len()));
            if self.collapsed.contains(&project.id) {
                continue;
            }
            self.rows.extend(
                tasks
                    .into_iter()
                    .map(|(index, schedule)| Line::Task(index, schedule)),
            );
        }
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        snapshot: &Snapshot,
        today: NaiveDate,
        selected_task: Option<i64>,
        editable: bool,
    ) -> Option<RowAction> {
        if !editable
            || !ui.input(|i| i.focused)
            || (self.drag.is_some()
                && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)))
        {
            self.cancel_drag();
        }
        ui.add_enabled_ui(self.drag.is_none(), |ui| self.controls(ui, snapshot, today));
        ui.add_space(7.0);
        if self.rows.is_empty() {
            ui.label(
                RichText::new(if self.hide_done {
                    "没有待办任务，取消「只看待办」可查看已完成排期"
                } else {
                    "当前项目没有任务"
                })
                .color(palette().muted),
            );
            return None;
        }

        let width = ui.available_width();
        let label_width = PROJECT_WIDTH.min(width * 0.39);
        let expanded = (width - label_width) / self.range.days as f32 >= 17.;
        let (header, _) = ui.allocate_exact_size(
            vec2(width, if expanded { 42. } else { 27. }),
            Sense::hover(),
        );
        ui.painter().text(
            header.left_center() + vec2(10.0, 0.0),
            Align2::LEFT_CENTER,
            "项目 / 任务",
            FontId::proportional(12.0),
            palette().muted,
        );
        let (_, track) = split_row(header, label_width);
        draw_grid(ui, track, self.range, today, true);

        let mut action = None;
        let mut jump = None;
        let mut collapse = None;
        let column = ui
            .ctx()
            .pointer_hover_pos()
            .filter(|p| {
                p.y >= header.top() && p.y < ui.max_rect().bottom() && track.x_range().contains(p.x)
            })
            .map(|p| self.range.column(track, p.x));
        if let Some(column) = column {
            let day_width = track.width() / self.range.days as f32;
            let x = track.left() + day_width * column as f32;
            ui.painter().rect_filled(
                Rect::from_min_max(
                    pos2(x, track.top()),
                    pos2(x + day_width, ui.max_rect().bottom()),
                ),
                3,
                palette().accent.gamma_multiply(0.085),
            );
        }
        ScrollArea::vertical()
            .id_salt("gantt_rows")
            .auto_shrink([false, false])
            .show_rows(ui, 41., self.rows.len(), |ui, visible| {
                for &line in &self.rows[visible] {
                    let (row, _) = ui.allocate_exact_size(vec2(width, 41.), Sense::hover());
                    let (label, track) = split_row(row, label_width);
                    draw_grid(ui, track, self.range, today, false);
                    match line {
                        Line::Project(index, count) => {
                            let project = &snapshot.projects[index];
                            drag::target(ui, row, Destination::Project(project.id));
                            let folded = self.collapsed.contains(&project.id);
                            let color = project_color(project.id);
                            let button = ui.interact(
                                label,
                                ui.id().with(("gantt_fold", project.id)),
                                Sense::click(),
                            );
                            button.widget_info(|| {
                                egui::WidgetInfo::selected(
                                    egui::WidgetType::CollapsingHeader,
                                    editable,
                                    !folded,
                                    project_label(project),
                                )
                            });
                            if button.clicked() && editable && self.drag.is_none() {
                                collapse = Some(project.id);
                            }
                            ui.painter().rect_filled(
                                label,
                                8,
                                if button.hovered() {
                                    palette().selected
                                } else {
                                    color.gamma_multiply(0.1)
                                },
                            );
                            style::focus_ring(ui, &button, label, 8);
                            let c = label.left_center() + vec2(14., 0.);
                            if folded {
                                super::paint_icon(ui.painter(), super::Icon::Chevron, c, color);
                            } else {
                                ui.painter().add(Shape::line(
                                    vec![c - vec2(4., 2.), c + vec2(0., 2.), c + vec2(4., -2.)],
                                    Stroke::new(1.5, color),
                                ));
                            }
                            style::bold_line(
                                ui.painter(),
                                Rect::from_min_max(
                                    label.min + vec2(28., 0.),
                                    label.max - vec2(36., 0.),
                                ),
                                project_label(project),
                                13.5,
                                color,
                            );
                            ui.painter().text(
                                label.right_center() - vec2(10., 0.),
                                Align2::RIGHT_CENTER,
                                count,
                                style::heading_font(12.),
                                color,
                            );
                            button.on_hover_text(format!(
                                "{} · {}",
                                project_label(project),
                                if folded {
                                    "展开任务"
                                } else {
                                    "收起任务"
                                }
                            ));
                        }
                        Line::Task(index, schedule) => {
                            let task = &snapshot.tasks[index];
                            let response = ui
                                .interact(
                                    label,
                                    ui.id().with(("gantt_task", task.id)),
                                    Sense::click_and_drag(),
                                )
                                .on_hover_text(&task.fields.title);
                            if editable {
                                drag::source(&response, task, label);
                                drag::shortcuts(&response, task);
                            }
                            if drag::dragging(ui.ctx())
                                && ui.rect_contains_pointer(track)
                                && let Some(pointer) = ui.ctx().pointer_interact_pos()
                            {
                                let column = self.range.column(track, pointer.x);
                                let day = self.range.start + Days::new(column);
                                let width = track.width() / self.range.days as f32;
                                let cell = Rect::from_min_size(
                                    track.min + vec2(column as f32 * width, 0.),
                                    vec2(width, track.height()),
                                );
                                drag::target(ui, cell, Destination::Date(day));
                            }
                            let selected = selected_task == Some(task.id)
                                || response.hovered()
                                || ui.rect_contains_pointer(track)
                                || self.drag.is_some_and(|d| d.task_id == task.id);
                            if selected {
                                ui.painter().rect_filled(label, 5, palette().selected);
                            }
                            let color = if task.completed() {
                                palette().muted
                            } else {
                                palette().ink
                            };
                            let title = task.fields.title.lines().next().unwrap_or_default();
                            draw_text(
                                ui,
                                label,
                                23.0,
                                if schedule.is_some() { 4.0 } else { 10.0 },
                                title,
                                13.0,
                                color,
                            );
                            if let Some(schedule) = schedule {
                                let event = draw_schedule(
                                    ui,
                                    track,
                                    self.range,
                                    task,
                                    schedule,
                                    BarInteraction {
                                        selected,
                                        editable,
                                        drag: &mut self.drag,
                                    },
                                );
                                let shown = self
                                    .drag
                                    .filter(|drag| drag.task_id == task.id)
                                    .map_or(schedule, |drag| drag.preview);
                                draw_text(
                                    ui,
                                    label,
                                    23.0,
                                    23.0,
                                    &shown.label(true, task.fields.start_date.is_some()),
                                    11.5,
                                    palette().muted,
                                );
                                match event {
                                    Some(BarAction::Jump(day)) => jump = Some(day),
                                    Some(BarAction::Open) if editable => {
                                        action = Some(RowAction::Open(index))
                                    }
                                    Some(BarAction::Reschedule(edit)) => {
                                        action = Some(RowAction::Reschedule(edit))
                                    }
                                    _ => {}
                                }
                            } else if let Some(edit) = schedule_blank(
                                ui,
                                track,
                                self.range,
                                task,
                                editable,
                                &mut self.drag,
                            ) {
                                action = Some(RowAction::Reschedule(edit));
                            }
                            if drag::lifted(ui.ctx(), task.id) {
                                ui.painter().rect_filled(
                                    label,
                                    4,
                                    palette().surface.gamma_multiply(0.7),
                                );
                            }
                            if editable && response.clicked() {
                                action = Some(RowAction::Open(index));
                            }
                        }
                    }
                }
            });
        if let Some(drag) = self.drag {
            let schedule = drag.preview;
            let mut label = schedule.label(
                true,
                snapshot
                    .tasks
                    .iter()
                    .find(|t| t.id == drag.task_id)
                    .unwrap()
                    .fields
                    .start_date
                    .is_some(),
            );
            if !schedule.milestone {
                label.push_str(&format!(
                    "  ·  {} 天",
                    (schedule.end - schedule.start).num_days() + 1
                ));
            }
            if let Some(pointer) = ui.ctx().pointer_interact_pos() {
                let width = 168_f32.min(track.width());
                let center = pos2(
                    pointer
                        .x
                        .clamp(track.left() + width / 2., track.right() - width / 2.),
                    pointer
                        .y
                        .clamp(track.bottom() + 38., ui.max_rect().bottom())
                        - 24.,
                );
                let painter = ui.ctx().layer_painter(egui::LayerId::new(
                    egui::Order::Tooltip,
                    egui::Id::new("gantt_dates"),
                ));
                painter.rect_filled(
                    Rect::from_center_size(center, vec2(width, 28.)),
                    7,
                    palette().ink,
                );
                painter.text(
                    center,
                    Align2::CENTER_CENTER,
                    label,
                    FontId::proportional(13.),
                    palette().surface,
                );
            }
        }
        if !ui.input(|input| input.pointer.primary_down()) {
            self.cancel_drag();
        }
        if let Some(id) = collapse {
            if !self.collapsed.remove(&id) {
                self.collapsed.insert(id);
            }
            self.index(snapshot);
            ui.ctx().request_repaint();
        }
        if let Some(date) = jump {
            self.focus(date);
        }
        action
    }

    fn controls(&mut self, ui: &mut Ui, snapshot: &Snapshot, today: NaiveDate) {
        let mut project = self.project;
        let previous_done = self.hide_done;
        ui.horizontal_wrapped(|ui| {
            let name = snapshot
                .projects
                .iter()
                .find(|item| Some(item.id) == project)
                .map_or("全部项目", project_label);
            egui::ComboBox::from_id_salt("gantt_project")
                .selected_text(name)
                .truncate()
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut project, None, "全部项目");
                    for item in &snapshot.projects {
                        ui.selectable_value(&mut project, Some(item.id), project_label(item));
                    }
                });
            ui.add_space(7.0);
            for (days, label) in [(14, "2 周"), (28, "4 周"), (84, "12 周")] {
                ui.selectable_value(&mut self.range.days, days, label);
            }
            ui.add_sized([116., 34.], style::toggle("只看待办", &mut self.hide_done));
        });
        if project != self.project || self.hide_done != previous_done {
            if let Some(id) = project {
                self.collapsed.remove(&id);
            }
            self.project = project;
            self.index(snapshot);
            let first = self.rows.iter().find_map(|line| match line {
                Line::Task(_, Some(schedule)) if schedule.end >= today => {
                    Some(schedule.start.max(today))
                }
                _ => None,
            });
            if let Some(day) = first
                && (day < self.range.start || day > self.range.end())
            {
                self.focus(day);
            }
        }
        ui.add_space(7.0);
        ui.horizontal(|ui| {
            let title_width = (ui.available_width() - 134.0).max(36.0);
            let dates = format!("{} – {}", self.range.start, self.range.end());
            let (rect, response) = ui.allocate_exact_size(vec2(title_width, 29.0), Sense::hover());
            style::bold_line(ui.painter(), rect, &dates, 15.0, palette().ink);
            response.on_hover_text(dates);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("›").on_hover_text("下一段排期").clicked() {
                    self.navigate(true);
                }
                if ui.button("今天").clicked() {
                    self.focus(today);
                }
                if ui.button("‹").on_hover_text("上一段排期").clicked() {
                    self.navigate(false);
                }
            });
        });
    }
}

fn schedule_blank(
    ui: &mut Ui,
    track: Rect,
    range: DateRange,
    task: &Task,
    editable: bool,
    drag: &mut Option<ScheduleDrag>,
) -> Option<ScheduleEdit> {
    let response = ui.interact(
        track,
        ui.id().with(("new_schedule", task.id)),
        if editable {
            Sense::click_and_drag()
        } else {
            Sense::hover()
        },
    );
    let width = track.width() / range.days as f32;
    if drag.is_none()
        && response.drag_started_by(PointerButton::Primary)
        && let Some(origin) = ui.input(|i| i.pointer.press_origin())
    {
        let column = range.column(track, origin.x);
        let day = range.date(column)?;
        let original = Schedule {
            start: day,
            end: day,
            milestone: false,
        };
        *drag = Some(ScheduleDrag {
            task_id: task.id,
            revision: task.revision,
            origin_x: track.left() + (column as f32 + 0.5) * width,
            day_width: width,
            part: DragPart::Create,
            original,
            preview: original,
        });
    }
    if let Some(active) = drag
        .as_mut()
        .filter(|d| d.task_id == task.id && d.part == DragPart::Create)
    {
        if let Some(pointer) = ui.ctx().pointer_interact_pos() {
            let column = range.column(track, pointer.x);
            active.update(track.left() + (column as f32 + 0.5) * width);
        }
        if let Some(rect) = schedule_rect(track, range, active.preview) {
            paint_schedule(
                ui.painter(),
                rect,
                range,
                active.preview,
                project_color(task.fields.project_id),
            );
        }
        ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
        if response.drag_stopped_by(PointerButton::Primary) {
            return active.edit(task);
        }
    } else if editable && response.hovered() && !drag::dragging(ui.ctx()) {
        let pointer = response.hover_pos()?;
        let column = range.column(track, pointer.x);
        let day = range.date(column)?;
        let rect = Rect::from_center_size(
            pos2(
                track.left() + (column as f32 + 0.5) * width,
                track.center().y,
            ),
            vec2(width, 14.),
        );
        ui.painter()
            .rect_filled(rect, 4, palette().accent.gamma_multiply(0.36));
        if response.double_clicked() {
            return Some(ScheduleEdit {
                task_id: task.id,
                revision: task.revision,
                start_date: None,
                due: Some(day.to_string()),
            });
        }
        response
            .on_hover_cursor(CursorIcon::Crosshair)
            .on_hover_text(format!(
                "{}  ·  拖出排期，双击设置截止日",
                day.format("%m月%d日")
            ));
    } else {
        ui.painter().text(
            track.left_center() + vec2(8., 0.),
            Align2::LEFT_CENTER,
            "未排期",
            FontId::proportional(11.),
            palette().muted,
        );
    }
    None
}

enum BarAction {
    Open,
    Jump(NaiveDate),
    Reschedule(ScheduleEdit),
}

struct BarInteraction<'a> {
    selected: bool,
    editable: bool,
    drag: &'a mut Option<ScheduleDrag>,
}

fn draw_schedule(
    ui: &mut Ui,
    track: Rect,
    range: DateRange,
    task: &Task,
    schedule: Schedule,
    interaction: BarInteraction<'_>,
) -> Option<BarAction> {
    let painter = ui.painter().with_clip_rect(track);
    let description = format!(
        "{}\n{}",
        task.fields.title,
        schedule.label(false, task.fields.start_date.is_some())
    );
    let day_width = track.width() / range.days as f32;
    let Some(bar) = schedule_rect(track, range, schedule) else {
        let before = schedule.end < range.start;
        let center = if before {
            track.left_center() + vec2(14.0, 0.0)
        } else {
            track.right_center() - vec2(14.0, 0.0)
        };
        let area = Rect::from_center_size(center, vec2(26.0, 29.0));
        let response = ui
            .interact(area, ui.id().with(("gantt_jump", task.id)), Sense::click())
            .on_hover_text(description);
        painter.text(
            center,
            Align2::CENTER_CENTER,
            if before { "←" } else { "→" },
            FontId::proportional(14.0),
            if response.hovered() {
                palette().accent
            } else {
                palette().muted
            },
        );
        return response.clicked().then_some(BarAction::Jump(if before {
            schedule.end
        } else {
            schedule.start
        }));
    };
    let resize_padding = if schedule.milestone {
        0.0
    } else {
        (24.0 - bar.width()).max(0.0) * 0.5
    };
    let hit = bar.expand2(vec2(resize_padding, 5.0)).intersect(track);
    let response = ui.interact(
        hit,
        ui.id().with(("gantt_bar", task.id)),
        if interaction.editable {
            Sense::click_and_drag()
        } else {
            Sense::hover()
        },
    );
    if interaction.editable
        && interaction.drag.is_none()
        && response.drag_started_by(PointerButton::Primary)
        && let Some(origin) = ui.input(|input| input.pointer.press_origin())
    {
        *interaction.drag = Some(ScheduleDrag {
            task_id: task.id,
            revision: task.revision,
            origin_x: origin.x,
            day_width,
            part: part_at(schedule, range, hit, origin.x),
            original: schedule,
            preview: schedule,
        });
    }
    let dragging = interaction
        .drag
        .as_mut()
        .filter(|drag| drag.task_id == task.id);
    let mut preview = schedule;
    let mut edit = None;
    let active = dragging.is_some();
    if let Some(drag) = dragging {
        if let Some(pointer) = ui.input(|input| input.pointer.interact_pos()) {
            drag.update(pointer.x);
        }
        preview = drag.preview;
        ui.ctx().set_cursor_icon(if drag.part == DragPart::Whole {
            CursorIcon::Grabbing
        } else {
            CursorIcon::ResizeHorizontal
        });
        if response.drag_stopped_by(PointerButton::Primary) {
            edit = drag.edit(task);
        }
    } else if response.hovered() {
        let hint = if interaction.editable {
            let part = response.hover_pos().map_or(DragPart::Whole, |pointer| {
                part_at(schedule, range, hit, pointer.x)
            });
            let (cursor, hint) = match (part, schedule.milestone) {
                (DragPart::Create, _) => unreachable!("blank track only"),
                (DragPart::Start, _) => (CursorIcon::ResizeHorizontal, "拖动调整开始日期"),
                (DragPart::End, _) => (CursorIcon::ResizeHorizontal, "拖动调整截止日期"),
                (DragPart::Whole, true) => (CursorIcon::Grab, "拖动调整日期"),
                (DragPart::Whole, false) => (CursorIcon::Grab, "拖动移动整段排期"),
            };
            ui.ctx().set_cursor_icon(cursor);
            format!("{description}\n{hint}")
        } else {
            description
        };
        response.clone().on_hover_text(hint);
    }

    let color = if task.completed() {
        palette().muted
    } else {
        project_color(task.fields.project_id)
    };
    let color = if active || interaction.selected || response.hovered() {
        color.lerp_to_gamma(palette().ink, 0.17)
    } else {
        color
    };
    if preview != schedule {
        painter.rect_stroke(
            bar,
            4,
            Stroke::new(1.0, color.gamma_multiply(0.45)),
            StrokeKind::Inside,
        );
    }
    if let Some(preview_bar) = schedule_rect(track, range, preview) {
        paint_schedule(&painter, preview_bar, range, preview, color);
    }
    if interaction.editable && response.hovered() && !active && !schedule.milestone {
        let handle = |x| {
            let rect = Rect::from_center_size(pos2(x, bar.center().y), vec2(3.0, 13.0));
            painter.rect_filled(rect, 1, Color32::WHITE);
            painter.rect_stroke(rect, 1, Stroke::new(1.0, color), StrokeKind::Inside);
        };
        if schedule.start >= range.start {
            handle(hit.left() + 3.0);
        }
        if schedule.end <= range.end() {
            handle(hit.right() - 3.0);
        }
    }
    if let Some(edit) = edit {
        Some(BarAction::Reschedule(edit))
    } else if response.clicked() {
        Some(BarAction::Open)
    } else {
        None
    }
}

fn part_at(schedule: Schedule, range: DateRange, hit: Rect, x: f32) -> DragPart {
    let edge_width = (hit.width() / 3.0).min(9.0);
    if schedule.milestone {
        DragPart::Whole
    } else if schedule.start >= range.start && x <= hit.left() + edge_width {
        DragPart::Start
    } else if schedule.end <= range.end() && x >= hit.right() - edge_width {
        DragPart::End
    } else {
        DragPart::Whole
    }
}

fn schedule_rect(track: Rect, range: DateRange, schedule: Schedule) -> Option<Rect> {
    let (start, end) = schedule.clipped(range)?;
    let day_width = track.width() / range.days as f32;
    let left = track.left() + start as f32 * day_width;
    let right = track.left() + end as f32 * day_width;
    let center = pos2((left + right) * 0.5, track.center().y);
    Some(if schedule.milestone {
        Rect::from_center_size(center, vec2(16.0, 23.0))
    } else {
        Rect::from_min_max(pos2(left, center.y - 10.), pos2(right, center.y + 10.))
    })
}

fn paint_schedule(
    painter: &egui::Painter,
    bar: Rect,
    range: DateRange,
    schedule: Schedule,
    color: Color32,
) {
    if schedule.milestone {
        let center = bar.center();
        painter.add(Shape::convex_polygon(
            vec![
                center + vec2(0.0, -6.0),
                center + vec2(6.0, 0.0),
                center + vec2(0.0, 6.0),
                center + vec2(-6.0, 0.0),
            ],
            color,
            Stroke::NONE,
        ));
    } else {
        painter.rect_filled(bar, 6, color);
        if bar.width() > 72. {
            let days = (schedule.end - schedule.start).num_days() + 1;
            painter.text(
                bar.center(),
                Align2::CENTER_CENTER,
                format!("{days} 天"),
                style::heading_font(12.),
                palette().on_accent,
            );
        }
        if schedule.start < range.start {
            painter.text(
                bar.left_center() + vec2(2.0, 0.0),
                Align2::LEFT_CENTER,
                "‹",
                FontId::proportional(11.0),
                palette().on_accent,
            );
        }
        if schedule.end > range.end() {
            painter.text(
                bar.right_center() - vec2(2.0, 0.0),
                Align2::RIGHT_CENTER,
                "›",
                FontId::proportional(11.0),
                palette().on_accent,
            );
        }
    }
}

fn split_row(row: Rect, label_width: f32) -> (Rect, Rect) {
    let middle = row.left() + label_width;
    (
        Rect::from_min_max(row.min, pos2(middle - 5.0, row.bottom())),
        Rect::from_min_max(pos2(middle, row.top()), row.max),
    )
}

fn draw_grid(ui: &Ui, track: Rect, range: DateRange, today: NaiveDate, header: bool) {
    let painter = ui.painter().with_clip_rect(track);
    let day_width = track.width() / range.days as f32;
    let every_day = day_width >= 17.;
    // Shade the full grid first: later weekend / today cells must not
    // overpaint the date centered across a week.
    for index in 0..range.days {
        let Some(day) = range.date(index) else {
            break;
        };
        let left = track.left() + index as f32 * day_width;
        let right = left + day_width;
        if day == today || day.weekday().number_from_monday() >= 6 {
            painter.rect_filled(
                Rect::from_min_max(pos2(left, track.top()), pos2(right, track.bottom())),
                0,
                if day == today {
                    palette().selected
                } else {
                    palette().soft
                },
            );
        }
        let monday = index % 7 == 0;
        if monday || every_day && day_width >= 35. {
            painter.vline(left, track.y_range(), Stroke::new(1.0, palette().border));
        }
    }
    if header {
        for index in 0..range.days {
            let Some(day) = range.date(index) else { break };
            let left = track.left() + index as f32 * day_width;
            let monday = index % 7 == 0;
            if every_day && monday {
                painter.text(
                    pos2(left + day_width * 3.5, track.top() + 10.),
                    Align2::CENTER_CENTER,
                    format!("{}月{}日", day.month(), day.day()),
                    FontId::proportional(12.),
                    palette().muted,
                );
            }
            if every_day || monday && (day_width >= 5.0 || index % 14 == 0) {
                let span = if every_day {
                    day_width
                } else {
                    day_width * if day_width >= 5.0 { 7.0 } else { 14.0 }
                };
                painter.text(
                    pos2(
                        left + span / 2.0,
                        if every_day {
                            track.bottom() - 11.
                        } else {
                            track.center().y
                        },
                    ),
                    Align2::CENTER_CENTER,
                    if every_day {
                        day.day().to_string()
                    } else {
                        format!("{}/{}", day.month(), day.day())
                    },
                    FontId::proportional(11.5),
                    if day == today {
                        palette().accent
                    } else {
                        palette().muted
                    },
                );
            }
        }
    }
    painter.hline(
        track.x_range(),
        track.bottom(),
        Stroke::new(1.0, palette().border),
    );
}

fn draw_text(ui: &Ui, rect: Rect, left: f32, top: f32, text: &str, size: f32, color: Color32) {
    let mut job = LayoutJob::simple_singleline(text.to_owned(), FontId::proportional(size), color);
    job.wrap.max_width = (rect.width() - left - 7.0).max(0.0);
    job.wrap.max_rows = 1;
    let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
    ui.painter()
        .with_clip_rect(rect)
        .galley(rect.left_top() + vec2(left, top), galley, color);
}

fn monday(date: NaiveDate) -> NaiveDate {
    date.checked_sub_days(Days::new(u64::from(date.weekday().num_days_from_monday())))
        .unwrap_or(date)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folded_projects_keep_their_header_and_filter_counts() -> anyhow::Result<()> {
        let mut db = crate::store::Store::open(std::path::Path::new(":memory:"))?;
        let project = db.create_project("设计")?;
        let task = db.create_task(crate::store::TaskFields {
            project_id: project,
            title: "改稿".into(),
            ..Default::default()
        })?;
        db.create_task(crate::store::TaskFields {
            project_id: project,
            title: "评审".into(),
            ..Default::default()
        })?;
        db.update_task(
            task.id,
            crate::store::TaskPatch {
                completed: Some(true),
                ..Default::default()
            },
        )?;
        let snapshot = db.snapshot()?;
        let mut gantt = Gantt::new(NaiveDate::from_ymd_opt(2026, 12, 26).unwrap());
        gantt.index(&snapshot);
        assert_eq!(gantt.rows.len(), 3);
        assert!(gantt.shows_task(&task));
        gantt.collapsed.insert(project);
        assert!(!gantt.shows_task(&task));
        gantt.index(&snapshot);
        assert!(matches!(gantt.rows.as_slice(), [Line::Project(_, 2)]));
        gantt.hide_done = true;
        gantt.index(&snapshot);
        assert!(matches!(gantt.rows.as_slice(), [Line::Project(_, 1)]));
        gantt.collapsed.clear();
        gantt.index(&snapshot);
        assert!(!gantt.shows_task(&db.task(task.id)?));
        assert!(matches!(
            gantt.rows.as_slice(),
            [Line::Project(_, 1), Line::Task(_, None)]
        ));
        Ok(())
    }

    #[test]
    fn blank_track_supports_backward_ranges_and_clamps_at_edges() {
        let start = NaiveDate::from_ymd_opt(2026, 12, 28).unwrap();
        let range = DateRange { start, days: 14 };
        let track = Rect::from_min_size(pos2(50., 0.), vec2(280., 30.));
        assert_eq!(range.column(track, 49.), 0);
        assert_eq!(range.column(track, 330.), 13);
        let day = range.date(range.column(track, 169.)).unwrap();
        let schedule = Schedule {
            start: day,
            end: day,
            milestone: false,
        };
        let backward = schedule.adjusted(DragPart::Create, -5);
        assert_eq!(backward.start, start);
        assert_eq!(backward.end.to_string(), "2027-01-02");
        assert_eq!(
            schedule.adjusted(DragPart::Create, 3).end,
            day + Days::new(3)
        );
    }

    #[test]
    fn overlapping_bars_clip_to_visible_days_and_keep_deadline_inclusive() {
        let day = |value| NaiveDate::from_ymd_opt(2026, 12, value).unwrap();
        let range = DateRange {
            start: day(14),
            days: 14,
        };
        let schedule = Schedule {
            start: day(10),
            end: day(16),
            milestone: false,
        };
        assert_eq!(schedule.clipped(range), Some((0, 3)));
        assert_eq!(
            Schedule {
                start: day(26),
                end: day(30),
                milestone: false
            }
            .clipped(range),
            Some((12, 14))
        );
        assert_eq!(
            Schedule {
                start: day(10),
                end: day(13),
                milestone: false
            }
            .clipped(range),
            None
        );
        assert_eq!(
            Schedule {
                start: day(18),
                end: day(18),
                milestone: true
            }
            .clipped(range),
            Some((4, 5))
        );
    }

    #[test]
    fn moving_and_resizing_keep_ranges_ordered_and_deadline_time_intact() {
        let day = |value| NaiveDate::from_ymd_opt(2026, 12, value).unwrap();
        let schedule = Schedule {
            start: day(16),
            end: day(19),
            milestone: false,
        };
        let shifted = schedule.adjusted(DragPart::Whole, 2);
        assert_eq!((shifted.start, shifted.end), (day(18), day(21)));
        let shortened = schedule.adjusted(DragPart::Start, 10);
        assert_eq!((shortened.start, shortened.end), (day(19), day(19)));
        let shortened = schedule.adjusted(DragPart::End, -10);
        assert_eq!((shortened.start, shortened.end), (day(16), day(16)));

        let mut task = Task {
            id: 5,
            fields: crate::store::TaskFields {
                start_date: Some("2026-12-16".to_owned()),
                due: Some("2026-12-19T14:30:00".to_owned()),
                ..Default::default()
            },
            completed_at: None,
            created_at: String::new(),
            updated_at: String::new(),
            revision: 3,
        };
        let drag = ScheduleDrag {
            task_id: task.id,
            revision: task.revision,
            origin_x: 0.0,
            day_width: 20.0,
            part: DragPart::Whole,
            original: schedule,
            preview: shifted,
        };
        let edit = drag.edit(&task).unwrap();
        assert_eq!(edit.revision, 3);
        assert_eq!(edit.start_date.as_deref(), Some("2026-12-18"));
        assert_eq!(edit.due.as_deref(), Some("2026-12-21T14:30:00"));
        task.fields.start_date = None;
        let milestone = Schedule::for_task(&task).unwrap();
        let edit = ScheduleDrag {
            original: milestone,
            preview: milestone.adjusted(DragPart::Whole, 1),
            ..drag
        }
        .edit(&task)
        .unwrap();
        assert!(edit.start_date.is_none());
        assert_eq!(edit.due.as_deref(), Some("2026-12-20T14:30:00"));
    }

    #[test]
    fn offscreen_ends_cannot_be_grabbed_as_resize_handles() {
        let day = |value| NaiveDate::from_ymd_opt(2026, 12, value).unwrap();
        let range = DateRange {
            start: day(14),
            days: 7,
        };
        let left_clipped = Schedule {
            start: day(11),
            end: day(19),
            milestone: false,
        };
        let right_clipped = Schedule {
            start: day(15),
            end: day(22),
            milestone: false,
        };
        let hit = Rect::from_min_max(pos2(0.0, 0.0), pos2(70.0, 24.0));
        assert_eq!(part_at(left_clipped, range, hit, 2.0), DragPart::Whole);
        assert_eq!(part_at(left_clipped, range, hit, 68.0), DragPart::End);
        assert_eq!(part_at(right_clipped, range, hit, 2.0), DragPart::Start);
        assert_eq!(part_at(right_clipped, range, hit, 68.0), DragPart::Whole);
    }
}
