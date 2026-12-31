use super::*;
use chrono::Days;
use std::time::Instant;

pub(super) struct Departure {
    id: i64,
    index: usize,
    group: usize,
    pub start: Option<Instant>,
}

impl Departure {
    pub fn finished(&self, ctx: &Context) -> bool {
        self.start.is_some_and(|start| {
            if ctx.style().animation_time == 0. || start.elapsed().as_secs_f32() >= 0.26 {
                true
            } else {
                ctx.request_repaint();
                false
            }
        })
    }

    fn paint(&self, ui: &mut Ui, task: &Task, project: &Project, today: &str) {
        let t = self.start.unwrap().elapsed().as_secs_f32();
        let shrink = egui::emath::easing::cubic_out(((t - 0.11) / 0.15).clamp(0., 1.));
        let (row, _) = ui.allocate_exact_size(
            vec2(ui.available_width(), task_row_height() * (1. - shrink)),
            Sense::hover(),
        );
        let mut painter = ui.painter().with_clip_rect(row);
        painter.multiply_opacity(1. - shrink);
        let rect = Rect::from_min_size(row.min, vec2(row.width(), task_row_height()))
            .shrink2(vec2(5., 1.));
        let fill = palette().accent.gamma_multiply(0.06 * (1. - shrink));
        painter.rect_filled(rect, 7, fill);
        paint_task_contents(
            &painter,
            rect,
            task,
            project,
            today,
            RowDetails::default(),
            false,
        );
        let check = row_check(rect).center();
        let amount = (t / 0.12).clamp(0., 1.);
        let radius = 9. + amount * 6.;
        painter.circle_stroke(
            check,
            radius,
            Stroke::new(1.5, palette().accent.gamma_multiply((1. - amount) * 0.65)),
        );
    }
}

pub(super) const GROUPS: [&str; 7] = ["置顶", "已逾期", "今天", "近期", "以后", "无日期", "已完成"];

pub(super) use crate::store::{group, quadrant};

impl PlanApp {
    pub(super) fn departure_for(&self, id: i64) -> Option<Departure> {
        let index = self
            .visible_rows
            .iter()
            .position(|&i| self.snapshot.tasks[i].id == id)?;
        let task = &self.snapshot.tasks[self.visible_rows[index]];
        Some(Departure {
            id,
            index,
            group: group(task, &self.today, &self.last_day),
            start: None,
        })
    }

    pub(super) fn overview_panel(&mut self, ctx: &Context, sliding: bool) {
        let today = Local::now().date_naive();
        let mut selected = None;
        let mut opened = None;
        let mut add = None;
        let compact = ctx.content_rect().height() < 700.;
        let p = palette();
        egui::SidePanel::right("overview")
            .resizable(false)
            .exact_width(style::detail_width(ctx))
            .frame(
                Frame::new()
                    .fill(p.panel())
                    .inner_margin(Margin::symmetric(21, 14)),
            )
            .show(ctx, |ui| {
                if sliding {
                    // During a slide this is scenery, not a second set of input targets.
                    ui.visuals_mut().disabled_alpha = 1.;
                    ui.disable();
                }
                ui.spacing_mut().item_spacing.y = 6.;
                let all = self.calendar_tasks.on(today);
                let pending = self
                    .calendar_tasks
                    .visible(today, &self.snapshot.tasks, true)
                    .len();
                let done = all.len() - pending;
                let ratio = if all.is_empty() {
                    0.
                } else {
                    done as f32 / all.len() as f32
                };
                let animated = if ui.style().animation_time == 0. {
                    ratio
                } else {
                    ctx.animate_value_with_time(ui.id().with("progress"), ratio, 0.22)
                };
                let (r, resp) = ui.allocate_exact_size(
                    vec2(ui.available_width(), if compact { 68. } else { 102. }),
                    Sense::click(),
                );
                let resp = resp.on_hover_text("查看今天到期的所有任务，不含逾期任务");
                resp.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::WidgetType::Button,
                        true,
                        format!("今天到期 {} 项，已完成 {done} 项", all.len()),
                    )
                });
                if resp.clicked() {
                    selected = Some(today);
                }
                let painter = ui.painter();
                painter.rect_filled(r, 14, if resp.hovered() { p.selected } else { p.soft });
                style::focus_ring(ui, &resp, r, 14);
                let radius = if compact { 23. } else { 32. };
                let c = r.left_center() + vec2(radius + if compact { 14. } else { 20. }, 0.);
                painter.circle_stroke(c, radius, Stroke::new(5., p.border));
                style::arc(painter, c, radius, animated, Stroke::new(5., p.accent));
                painter.text(
                    c,
                    Align2::CENTER_CENTER,
                    if all.is_empty() {
                        "—".to_owned()
                    } else {
                        format!("{:.0}%", ratio * 100.)
                    },
                    style::heading_font(if compact { 13. } else { 16. }),
                    p.ink,
                );
                let left = c.x + radius + 18.;
                painter.text(
                    pos2(left, c.y - 13.),
                    Align2::LEFT_CENTER,
                    "今日进度",
                    style::heading_font(16.),
                    p.ink,
                );
                let detail = if all.is_empty() {
                    "今天没有到期任务".to_owned()
                } else {
                    format!("已完成 {done} / {}", all.len())
                };
                painter.text(
                    pos2(left, c.y + 14.),
                    Align2::LEFT_CENTER,
                    detail,
                    FontId::proportional(13.),
                    p.muted,
                );
                paint_icon(
                    painter,
                    Icon::Chevron,
                    r.right_center() - vec2(16., 0.),
                    p.muted,
                );
                ui.add_space(if compact { 6. } else { 17. });
                if let Some(day) = self.overview.show_month(
                    ui,
                    today,
                    calendar::MonthContent::Overview(&self.calendar_tasks),
                ) {
                    self.overview.select(day);
                    self.preview_day = true;
                    ctx.request_repaint();
                }
                ui.add_space(if compact { 3. } else { 13. });
                ui.separator();
                ui.add_space(6.);
                let date = if self.preview_day {
                    Some(self.overview.selected())
                } else {
                    self.calendar_tasks
                        .next_open_day(today, &self.snapshot.tasks)
                };
                ui.horizontal(|ui| {
                    ui.label(style::heading(
                        if self.preview_day {
                            "当日安排"
                        } else {
                            "接下来"
                        },
                        17.,
                    ));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add_enabled_ui(
                                self.ready && !self.busy && self.new_draft.is_none(),
                                |ui| {
                                    icon_button(ui, Icon::Plus, "在这天新建任务")
                                        .on_disabled_hover_text("请先保存已有的新任务草稿")
                                },
                            )
                            .inner
                            .clicked()
                        {
                            add = Some(date.unwrap_or(today));
                        }
                        if self.preview_day && ui.small_button("接下来").clicked() {
                            self.preview_day = false;
                            self.overview.select(today);
                            ctx.request_repaint();
                        }
                        if let Some(day) = date
                            && icon_button(ui, Icon::Arrow, "在日历里查看当天").clicked()
                        {
                            selected = Some(day);
                        }
                    });
                });
                if let Some(day) = date {
                    let rows =
                        self.calendar_tasks
                            .visible(day, &self.snapshot.tasks, !self.preview_day);
                    let weekday = calendar::WEEKDAYS[day.weekday().num_days_from_monday() as usize];
                    let label = format!(
                        "{}月{}日  周{}    ·    {} 项",
                        day.month(),
                        day.day(),
                        weekday,
                        rows.len()
                    );
                    if ui.link(RichText::new(label).size(13.)).clicked() {
                        selected = Some(day);
                    }
                    ui.add_space(4.);
                    if rows.is_empty() {
                        field_label(ui, "这一天还没有安排");
                    }
                    egui::ScrollArea::vertical()
                        .id_salt(("upcoming", day))
                        .auto_shrink([false, false])
                        .show_rows(ui, 44., rows.len(), |ui, range| {
                            for n in range {
                                let index = rows[n];
                                let task = &self.snapshot.tasks[index];
                                let (r, resp) = ui.allocate_exact_size(
                                    vec2(ui.available_width(), 44.),
                                    Sense::click_and_drag(),
                                );
                                resp.widget_info(|| {
                                    egui::WidgetInfo::labeled(
                                        egui::WidgetType::Button,
                                        true,
                                        &task.fields.title,
                                    )
                                });
                                if !self.busy && !self.selection.active() {
                                    drag::source(&resp, task, r);
                                    drag::shortcuts(&resp, task);
                                }
                                if resp.hovered() {
                                    ui.painter().rect_filled(r, 9, p.soft);
                                }
                                style::focus_ring(ui, &resp, r, 9);
                                let color = if task.completed() {
                                    p.muted
                                } else {
                                    style::project_color(task.fields.project_id)
                                };
                                let t = task
                                    .fields
                                    .due
                                    .as_deref()
                                    .and_then(|s| s.get(11..16))
                                    .unwrap_or("全天");
                                let mark = r.left_center() + vec2(63., 0.);
                                ui.painter().text(
                                    r.left_center() + vec2(5., 0.),
                                    Align2::LEFT_CENTER,
                                    t,
                                    FontId::proportional(13.),
                                    p.muted,
                                );
                                ui.painter().vline(
                                    mark.x,
                                    (r.top() + 4.)..=(r.bottom() - 4.),
                                    Stroke::new(1., p.border),
                                );
                                ui.painter()
                                    .circle(mark, 4., color, Stroke::new(1., p.surface));
                                let area =
                                    Rect::from_min_max(r.min + vec2(78., 0.), r.max - vec2(5., 0.));
                                let label = if task.completed() {
                                    format!("已完成 · {}", task.fields.title)
                                } else {
                                    task.fields.title.clone()
                                };
                                let clipped = style::paint_line(
                                    ui.painter(),
                                    area,
                                    &label,
                                    14.,
                                    if task.completed() { p.muted } else { p.ink },
                                );
                                if drag::lifted(ctx, task.id) {
                                    ui.painter()
                                        .rect_filled(r, 8, p.surface.gamma_multiply(0.72));
                                }
                                if resp.clicked() && !self.busy && !self.selection.active() {
                                    opened = Some(index);
                                }
                                if clipped {
                                    resp.on_hover_text(&task.fields.title);
                                }
                            }
                        });
                } else {
                    field_label(ui, "还没有后续安排");
                }
            });
        if let Some(i) = opened {
            self.open_editor(ctx, i);
        }
        if let Some(day) = selected {
            self.calendar.select(day);
            self.select_calendar(CalendarView::Day);
        } else if let Some(day) = add {
            self.new_task(ctx);
            let editor = self.editor.as_mut().expect("new task editor");
            editor.due = day.to_string();
        }
    }

    pub(super) fn grouped_list(&mut self, ui: &mut Ui) -> Option<RowAction> {
        let mut action = None;
        let list_id = ui.id().with((
            "list",
            self.view.title(&self.snapshot.projects),
            self.view.project(),
        ));
        let mut hidden = [false; GROUPS.len()];
        let mut defer = None;
        let locate = self.locate.take().and_then(|id| {
            self.visible_rows
                .iter()
                .position(|&i| self.snapshot.tasks[i].id == id)
                .map(|i| self.visible_rows[i])
        });
        let mut display = std::borrow::Cow::Borrowed(self.visible_rows.as_slice());
        let departure = self
            .departure
            .as_ref()
            .filter(|d| d.start.is_some())
            .and_then(|d| {
                self.snapshot
                    .tasks
                    .iter()
                    .position(|t| t.id == d.id && t.completed())
                    .map(|i| (i, d))
            });
        if let Some((i, d)) = departure {
            let at = d.index.min(display.len());
            display.to_mut().insert(at, i);
        }
        let group_of = |i: &usize| {
            if let Some((idx, d)) = departure
                && idx == *i
            {
                return d.group;
            }
            group(&self.snapshot.tasks[*i], &self.today, &self.last_day)
        };
        egui::ScrollArea::vertical()
            .id_salt(list_id)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.;
                drag::scroll(ui);
                for rows in display.chunk_by(|a, b| group_of(a) == group_of(b)) {
                    let index = group_of(&rows[0]);
                    let color = match index {
                        0 => palette().amber,
                        1 => palette().danger,
                        2 => palette().accent,
                        _ => palette().ink,
                    };
                    let title = style::heading(format!("{}   {}", GROUPS[index], rows.len()), 14.)
                        .color(color);
                    ui.add_space(4.);
                    let reveal = locate.is_some_and(|i| rows.contains(&i));
                    let group = egui::CollapsingHeader::new(title)
                        .open(reveal.then_some(true))
                        .default_open(true)
                        .id_salt((list_id, index))
                        .show_unindented(ui, |ui| {
                            ui.add_space(5.);
                            style::sheet()
                                .inner_margin(Margin::symmetric(5, 3))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.spacing_mut().item_spacing.y = 0.;
                                    for (row_number, &position) in rows.iter().enumerate() {
                                        if let Some((i, d)) = departure
                                            && position == i
                                        {
                                            let task = &self.snapshot.tasks[position];
                                            d.paint(ui, task, self.task_project(task), &self.today);
                                            continue;
                                        }
                                        if Some(position) == locate {
                                            ui.scroll_to_rect(
                                                Rect::from_min_size(
                                                    ui.next_widget_position(),
                                                    vec2(ui.available_width(), task_row_height()),
                                                ),
                                                Some(Align::Center),
                                            );
                                        }
                                        if !ui.is_rect_visible(Rect::from_min_size(
                                            ui.next_widget_position(),
                                            vec2(ui.available_width(), task_row_height()),
                                        )) {
                                            ui.add_space(task_row_height());
                                            continue;
                                        }
                                        if row_number > 0 {
                                            let rect = ui.available_rect_before_wrap();
                                            ui.painter().hline(
                                                rect.left() + 53. ..=rect.right() - 13.,
                                                rect.top(),
                                                Stroke::new(
                                                    1.,
                                                    palette().border.gamma_multiply(0.75),
                                                ),
                                            );
                                        }
                                        let neighbors =
                                            [row_number.checked_sub(1), Some(row_number + 1)].map(
                                                |n| {
                                                    n.and_then(|j| rows.get(j))
                                                        .map(|&j| self.snapshot.tasks[j].id)
                                                },
                                            );
                                        if let Some(event) = self.list_row(ui, position, neighbors)
                                        {
                                            action = Some(event);
                                        }
                                    }
                                });
                        });
                    if index == 0 {
                        paint_icon(
                            ui.painter(),
                            Icon::Pin,
                            group.header_response.rect.right_center() + vec2(13., 0.),
                            palette().amber,
                        );
                    }
                    hidden[index] = !group.fully_open();
                    if index == 1
                        && !hidden[index]
                        && !self.selection.active()
                        && !self.busy
                        && departure.is_none()
                        && !drag::dragging(ui.ctx())
                    {
                        let rect = Rect::from_center_size(
                            pos2(
                                ui.max_rect().right() - 24.,
                                group.header_response.rect.center().y,
                            ),
                            vec2(48., 22.),
                        );
                        let button = ui
                            .interact(rect, list_id.with("postpone"), Sense::click())
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                        if button.hovered() {
                            ui.painter().rect_filled(rect, 6, palette().selected);
                        }
                        ui.painter().text(
                            rect.center(),
                            Align2::CENTER_CENTER,
                            "顺延",
                            FontId::proportional(12.5),
                            palette().accent,
                        );
                        egui::Popup::menu(&button)
                            .id(egui::Id::new("postpone_tasks"))
                            .show(|ui| {
                                field_label(ui, &format!("将本组 {} 项顺延至", rows.len()));
                                if let Some(dest) = selection::date_choices(ui) {
                                    let today = Local::now().date_naive();
                                    defer = Some(
                                        rows.iter()
                                            .filter_map(|&i| {
                                                let task = &self.snapshot.tasks[i];
                                                drag::patch_for(
                                                    task,
                                                    &dest,
                                                    today,
                                                    &self.snapshot.projects,
                                                )
                                                .map(|(patch, _)| (task.id, patch))
                                            })
                                            .collect::<Vec<_>>(),
                                    );
                                }
                            });
                    }
                    if drag::dragging(ui.ctx()) && !self.selection.active() {
                        let mut section = group.header_response.rect;
                        if let Some(body) = &group.body_response {
                            section = section.union(body.rect);
                        }
                        section.max.x = ui.max_rect().right();
                        if ui.rect_contains_pointer(section) {
                            let rect = section.expand(3.);
                            ui.painter().rect_filled(
                                rect,
                                9,
                                palette().accent.gamma_multiply(0.055),
                            );
                            ui.painter().rect_stroke(
                                rect,
                                9,
                                Stroke::new(1., palette().accent.gamma_multiply(0.58)),
                                egui::StrokeKind::Inside,
                            );
                        }
                    }
                    let dest = match index {
                        0 => Some(Destination::Pin(true)),
                        2 => Some(Destination::Date(Local::now().date_naive())),
                        5 => Some(Destination::NoDate),
                        _ => None,
                    };
                    if let Some(dest) = dest {
                        let mut header = group.header_response.rect;
                        header.max.x = ui.max_rect().right();
                        drag::target(ui, header, dest);
                    }
                    ui.add_space(8.);
                }
            });
        self.selection.set_hidden(hidden);
        if let Some(changes) = defer {
            let text = format!("已顺延 {} 项任务", changes.len());
            self.apply_actions(changes, text);
        }
        action
    }

    pub(super) fn matrix(&mut self, ui: &mut Ui) -> Option<RowAction> {
        let mut action = None;
        let mut new_in = None;
        let mut buckets: [Vec<usize>; 4] = Default::default();
        for &i in &self.visible_rows {
            buckets[quadrant(&self.snapshot.tasks[i], &self.today)].push(i);
        }
        let colors = [
            palette().danger,
            palette().amber,
            palette().project_colors[0],
            palette().project_colors[1],
        ];
        let labels = ["重要且紧急", "重要不紧急", "紧急不重要", "不紧急不重要"];
        let height = (ui.available_height() - 14.) / 2.;
        for row in 0..2 {
            ui.columns(2, |columns| {
                for (column, ui) in columns.iter_mut().enumerate() {
                    let i = row * 2 + column;
                    let card_rect = style::sheet()
                        .inner_margin(Margin::same(11))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.set_height(height - 24.);
                            ui.horizontal(|ui| {
                                let (badge, _) =
                                    ui.allocate_exact_size(vec2(29., 27.), Sense::hover());
                                ui.painter()
                                    .rect_filled(badge, 8, colors[i].gamma_multiply(0.12));
                                ui.painter().text(
                                    badge.center(),
                                    Align2::CENTER_CENTER,
                                    ["I", "II", "III", "IV"][i],
                                    style::heading_font(13.),
                                    colors[i],
                                );
                                ui.label(style::heading(labels[i], 14.).color(colors[i]));
                                field_label(ui, &buckets[i].len().to_string());
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui
                                        .add_enabled_ui(
                                            self.ready
                                                && !self.busy
                                                && self.new_draft.is_none()
                                                && self.editor.is_none(),
                                            |ui| icon_button(ui, Icon::Plus, "在此象限新建"),
                                        )
                                        .inner
                                        .clicked()
                                    {
                                        new_in = Some(i);
                                    }
                                });
                            });
                            if buckets[i].is_empty() {
                                ui.painter().text(
                                    ui.available_rect_before_wrap().center(),
                                    Align2::CENTER_CENTER,
                                    "拖入任务或点右上角添加",
                                    FontId::proportional(13.),
                                    palette().muted,
                                );
                            } else if let Some(event) =
                                self.task_list(ui, &buckets[i], ui.id().with(i))
                            {
                                action = Some(event);
                            }
                        })
                        .response
                        .rect;
                    drag::target(ui, card_rect, Destination::Quadrant(i));
                }
            });
        }
        if let Some(i) = new_in {
            let mut draft = Draft::new(
                INBOX_ID,
                if i % 2 == 0 {
                    self.today.clone()
                } else {
                    String::new()
                },
            );
            if i < 2 {
                draft.fields.priority = 1;
            }
            self.editor = Some(draft);
        }
        action
    }
}

#[derive(Default)]
pub(super) struct Summary {
    range: usize,
    project: Option<i64>,
    status: Option<String>,
    notes: bool,
    copied_at: Option<Instant>,
}

impl Summary {
    pub(super) fn show(&mut self, ctx: &Context, snapshot: &Snapshot) -> Option<usize> {
        let today = Local::now().date_naive();
        let monday = today - Days::new(today.weekday().num_days_from_monday() as u64);
        let periods = [
            ("本周", monday, monday + Days::new(6)),
            ("上周", monday - Days::new(7), monday - Days::new(1)),
            ("今天", today, today),
            ("未来 7 天", today, today + Days::new(6)),
        ];
        use crate::store::{DONE, OPEN, PENDING};
        egui::SidePanel::right("summary_settings")
            .exact_width((ctx.content_rect().width() * 0.225).clamp(213., 310.))
            .resizable(false)
            .frame(
                Frame::new()
                    .fill(palette().panel())
                    .inner_margin(Margin::same(18)),
            )
            .show(ctx, |ui| {
                ui.label(style::heading("摘要设置", 19.));
                ui.add_space(16.);
                field_label(ui, "日期范围");
                egui::ComboBox::from_id_salt("period")
                    .width(ui.available_width())
                    .selected_text(periods[self.range].0)
                    .show_ui(ui, |ui| {
                        for (i, (label, _, _)) in periods.iter().enumerate() {
                            ui.selectable_value(&mut self.range, i, *label);
                        }
                    });
                field_label(ui, "项目");
                let project = snapshot
                    .projects
                    .iter()
                    .find(|p| Some(p.id) == self.project);
                egui::ComboBox::from_id_salt("project")
                    .width(ui.available_width())
                    .truncate()
                    .selected_text(project.map_or("全部项目", project_label))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.project, None, "全部项目");
                        for p in &snapshot.projects {
                            ui.selectable_value(&mut self.project, Some(p.id), project_label(p));
                        }
                    });
                field_label(ui, "状态");
                let current = snapshot
                    .projects
                    .iter()
                    .find(|p| Some(p.id) == self.project);
                let mut states = vec![OPEN, PENDING];
                if let Some(p) = current {
                    states.extend(p.stages.iter().map(String::as_str));
                }
                states.push(DONE);
                if project.map(|p| p.id) != self.project
                    || self.status.as_deref().is_some_and(|s| !states.contains(&s))
                {
                    self.status = None;
                }
                egui::ComboBox::from_id_salt("status")
                    .width(ui.available_width())
                    .truncate()
                    .selected_text(self.status.as_deref().unwrap_or("全部状态"))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.status, None, "全部状态");
                        for name in states {
                            ui.selectable_value(&mut self.status, Some(name.to_owned()), name);
                        }
                    });
                ui.add_space(8.);
                ui.add(style::toggle("包含任务备注", &mut self.notes));
                ui.add_space(10.);
                ui.label(
                    RichText::new("待办按截止日，已完成按完成日统计。")
                        .size(12.)
                        .color(palette().muted),
                );
            });
        let (_, start, end) = periods[self.range];
        let mut all = Vec::new();
        let mut finished = 0;
        for (i, task) in snapshot.tasks.iter().enumerate() {
            if self.project.is_some_and(|p| p != task.fields.project_id) {
                continue;
            }
            let day = if let Some(completed) = &task.completed_at {
                chrono::DateTime::parse_from_rfc3339(completed)
                    .ok()
                    .map(|d| d.with_timezone(&Local).date_naive())
            } else {
                task.due_day().and_then(parse_day)
            };
            if let Some(day) = day.filter(|d| (start..=end).contains(d)) {
                finished += usize::from(task.completed());
                all.push((i, day));
            }
        }
        let total = all.len();
        let p = palette();
        let mut open = None;
        egui::CentralPanel::default()
            .frame(page_frame())
            .show(ctx, |ui| {
                let mut copy = false;
                style::page_transition(ui, View::Summary);
                let caption = format!(
                    "{} — {}",
                    start.format("%Y年%-m月%-d日"),
                    end.format("%-m月%-d日")
                );
                page_heading(ui, "摘要", Some(&caption), |ui| {
                    let copied = self
                        .copied_at
                        .is_some_and(|time| time.elapsed().as_secs_f32() < 1.8);
                    copy = ui
                        .add_enabled(
                            total > 0,
                            primary_button(if copied { "已复制" } else { "复制摘要" }),
                        )
                        .clicked();
                });
                ui.add_space(15.);
                if total > 0 {
                    ui.columns(3, |columns| {
                        for (col, (name, filter, count, tone)) in columns.iter_mut().zip([
                            ("全部", None, total, p.ink),
                            ("待办", Some(OPEN), total - finished, p.amber),
                            ("已完成", Some(DONE), finished, p.accent),
                        ]) {
                            let (r, resp) = col.allocate_exact_size(
                                vec2(
                                    col.available_width(),
                                    if col.available_width() < 146. {
                                        74.
                                    } else {
                                        90.
                                    },
                                ),
                                Sense::click(),
                            );
                            let selected = self.status.as_deref() == filter;
                            resp.widget_info(|| {
                                egui::WidgetInfo::selected(
                                    egui::WidgetType::SelectableLabel,
                                    true,
                                    selected,
                                    format!("{name} {count} 项"),
                                )
                            });
                            if resp.clicked() {
                                self.status = filter.map(str::to_owned);
                                ctx.request_repaint();
                            }
                            let fill = if selected {
                                p.selected
                            } else if resp.hovered() {
                                p.side
                            } else {
                                p.surface
                            };
                            col.painter().rect(
                                r,
                                13,
                                fill,
                                Stroke::new(1., if selected { p.accent } else { p.border }),
                                egui::StrokeKind::Inside,
                            );
                            style::focus_ring(col, &resp, r, 13);
                            col.painter().text(
                                r.left_center() + vec2(15., -16.),
                                Align2::LEFT_CENTER,
                                name,
                                FontId::proportional(13.),
                                p.muted,
                            );
                            col.painter().text(
                                r.left_center() + vec2(15., 12.),
                                Align2::LEFT_CENTER,
                                count,
                                style::heading_font(23.),
                                tone,
                            );
                            if r.width() > 148. {
                                let c = r.right_center() - vec2(34., 0.);
                                col.painter()
                                    .circle_stroke(c, 17., Stroke::new(3., p.border));
                                style::arc(
                                    col.painter(),
                                    c,
                                    17.,
                                    count as f32 / total as f32,
                                    Stroke::new(3., tone),
                                );
                            }
                        }
                    });
                    ui.add_space(12.);
                }
                all.retain(|(i, _)| {
                    let t = &snapshot.tasks[*i];
                    self.status.as_deref().is_none_or(|s| {
                        if s == OPEN {
                            !t.completed()
                        } else {
                            t.status() == s
                        }
                    })
                });
                all.sort_by_key(|&(i, d)| (snapshot.tasks[i].completed(), d));
                if copy {
                    let mut report = format!("{caption}\n");
                    let mut section = None;
                    for &(i, day) in &all {
                        let t = &snapshot.tasks[i];
                        if section != Some(t.completed()) {
                            let label = if t.completed() { DONE } else { "待办" };
                            report.push_str(&format!("\n{label}\n"));
                            section = Some(t.completed());
                        }
                        report.push_str(&format!(
                            "•  {}    {}",
                            day.format("%m/%d"),
                            t.fields.title
                        ));
                        if !t.completed()
                            && let Some(stage) = &t.fields.stage
                        {
                            report.push_str(&format!("    〔{stage}〕"));
                        }
                        report.push('\n');
                        if self.notes && !t.fields.notes.trim().is_empty() {
                            report.push_str(&format!("    {}\n", t.fields.notes.trim()));
                        }
                    }
                    if all.is_empty() {
                        report.push_str("当前筛选下没有任务。");
                    }
                    ctx.copy_text(report);
                    self.copied_at = Some(Instant::now());
                    ctx.request_repaint_after(std::time::Duration::from_millis(1850));
                }
                if all.is_empty() {
                    ui.vertical_centered(|ui| {
                        ui.add_space(25.);
                        if ui.available_height() > 180. {
                            art::paper(ui, false);
                        }
                        ui.label(style::heading("当前筛选下没有任务", 16.));
                        field_label(ui, "可以更换日期范围或项目");
                    });
                    return;
                }
                field_label(ui, &format!("共 {} 项  ·  按日期排列", all.len()));
                ui.add_space(4.);
                let scroll = egui::ScrollArea::vertical()
                    .id_salt((
                        "report_rows",
                        self.range,
                        self.project,
                        &self.status,
                        self.notes,
                    ))
                    .auto_shrink([false, false]);
                let mut paint = |ui: &mut Ui, range: std::ops::Range<usize>| {
                    for &(i, day) in &all[range] {
                        let t = &snapshot.tasks[i];
                        let note = if self.notes {
                            t.fields.notes.trim()
                        } else {
                            ""
                        };
                        let r = style::sheet()
                            .inner_margin(Margin::symmetric(14, 9))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                let (row, _) = ui.allocate_exact_size(
                                    vec2(ui.available_width(), 32.),
                                    Sense::hover(),
                                );
                                let mark = pos2(row.left() + 10., row.center().y);
                                paint_icon(
                                    ui.painter(),
                                    if t.completed() {
                                        Icon::Done
                                    } else {
                                        Icon::Tasks
                                    },
                                    mark,
                                    if t.completed() { p.accent } else { p.muted },
                                );
                                let ink = if t.completed() { p.muted } else { p.ink };
                                let label = Rect::from_min_max(
                                    row.min + vec2(31., 0.),
                                    row.max - vec2(60., 0.),
                                );
                                style::paint_line(ui.painter(), label, &t.fields.title, 14.5, ink);
                                ui.painter().text(
                                    row.right_center(),
                                    Align2::RIGHT_CENTER,
                                    day.format("%m/%d"),
                                    FontId::proportional(13.),
                                    p.muted,
                                );
                                let project = snapshot
                                    .projects
                                    .iter()
                                    .find(|p| p.id == t.fields.project_id)
                                    .expect("summary project");
                                let (line, _) = ui.allocate_exact_size(
                                    vec2(ui.available_width(), 17.),
                                    Sense::hover(),
                                );
                                text_line(
                                    ui,
                                    Rect::from_min_max(line.min + vec2(31., -4.), line.max),
                                    &format!("{}   ·   {}", project_label(project), t.status()),
                                    12.5,
                                    p.muted,
                                );
                                if !note.is_empty() {
                                    ui.add(
                                        egui::Label::new(RichText::new(note).size(13.5))
                                            .wrap()
                                            .selectable(true),
                                    );
                                }
                            })
                            .response
                            .rect;
                        let btn = ui.interact(
                            Rect::from_min_size(r.min, vec2(r.width(), 76.)),
                            ui.id().with(("summary_task", t.id)),
                            Sense::click(),
                        );
                        btn.widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::WidgetType::Button,
                                true,
                                &t.fields.title,
                            )
                        });
                        if btn.hovered() || btn.has_focus() {
                            ui.painter().rect_stroke(
                                r,
                                14,
                                Stroke::new(1.3, p.accent),
                                egui::StrokeKind::Inside,
                            );
                        }
                        if btn
                            .on_hover_text(format!("打开任务 · {}", t.fields.title))
                            .clicked()
                        {
                            open = Some(i);
                        }
                    }
                };
                if self.notes {
                    scroll.show(ui, |ui| paint(ui, 0..all.len()));
                } else {
                    scroll.show_rows(ui, 76., all.len(), paint);
                }
            });
        open
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn week_and_quadrant_boundaries() {
        let today = "2026-12-22";
        let end = "2026-12-28";
        let mut task = Task {
            id: 1,
            fields: TaskFields::default(),
            completed_at: None,
            created_at: String::new(),
            updated_at: String::new(),
            revision: 1,
        };
        assert_eq!(quadrant(&task, today), 3);
        for (day, inside, section) in [
            ("2026-12-21", true, 1),
            (today, true, 2),
            (end, true, 3),
            ("2026-12-29", false, 4),
        ] {
            task.fields.due = Some(day.into());
            assert_eq!(View::Week.matches(&task, today, end), inside);
            assert_eq!(group(&task, today, end), section);
        }
        task.fields.priority = 1;
        assert_eq!(quadrant(&task, today), 1);
        task.fields.due = Some(today.into());
        assert_eq!(quadrant(&task, today), 0);
        task.fields.pinned = true;
        assert_eq!(group(&task, today, end), 0);
        task.completed_at = Some(today.into());
        assert!(!View::Week.matches(&task, today, end));
        assert_eq!(group(&task, today, end), 6);
    }
}
