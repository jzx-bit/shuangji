use super::*;
use crate::store::{OrderChange, TaskPatch};
use egui::{CursorIcon, DragAndDrop, Id, PointerButton, StrokeKind};
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
struct Source {
    id: i64,
    revision: i64,
}

#[derive(Clone)]
pub(super) enum Destination {
    Date(NaiveDate),
    Project(i64),
    Priority(u8),
    Label(String),
    Quadrant(usize),
    Complete(bool),
    Pin(bool),
    NoDate,
    Row(i64, bool),
    Focus,
    Duplicate,
    Delete,
    Stage(i64, String),
}

#[derive(Clone)]
struct Target {
    destination: Destination,
    rect: Rect,
}

pub(super) use crate::store::Sort;

enum Pending {
    Drop(String),
    Undo,
}

#[derive(Default)]
pub(super) struct Motion {
    pending: Option<Pending>,
    notice: Option<Notice>,
    follow_date: Option<NaiveDate>,
}

struct Notice {
    message: String,
    undo: Option<Box<Change>>,
    until: Instant,
    task: Option<i64>,
}

impl Motion {
    pub(super) fn notify(&mut self, message: String, undo: Option<Box<Change>>) {
        self.notice = Some(Notice {
            message,
            undo,
            task: None,
            until: Instant::now() + Duration::from_secs(7),
        });
    }

    pub(super) fn saved(&mut self, task: i64, day: Option<&str>, created: bool) {
        let verb = if created {
            "已添加任务"
        } else {
            "已保存，任务已移出当前列表"
        };
        self.notice = Some(Notice {
            message: day.map_or_else(|| verb.into(), |date| format!("{verb} · {date}")),
            task: Some(task),
            undo: None,
            until: Instant::now() + Duration::from_secs(5),
        });
    }

    pub(super) fn cancel_navigation(&mut self) {
        self.follow_date = None;
    }

    pub(super) fn clear(&mut self) {
        self.cancel_navigation();
        self.pending = None;
        self.notice = None;
    }
}

pub(super) fn landing(ctx: &Context, id: i64) -> Option<f32> {
    let (task, start) = ctx.data(|data| data.get_temp::<(i64, Instant)>(Id::new("landed_task")))?;
    if task != id {
        return None;
    }
    if ctx.style().animation_time == 0. {
        return None;
    }
    let remaining = 1. - start.elapsed().as_secs_f32() / 0.6;
    if remaining <= 0. {
        return None;
    }
    ctx.request_repaint();
    Some(remaining * remaining)
}

struct Lift {
    batch: bool,
    task: Source,
    origin: egui::Pos2,
    row: Rect,
    started: Instant,
}

impl Lift {
    fn card(&self, pointer: egui::Pos2, bounds: Rect, board: bool) -> Rect {
        // Keep the grab point fixed, even when the source scrolls out of view.
        let size = if board {
            self.row.size().min(bounds.size())
        } else {
            vec2(
                self.row.width().clamp(288., 930.).min(bounds.width()),
                task_row_height(),
            )
        };
        let grab = (self.origin - self.row.min) / self.row.size();
        let top_left = pointer - grab * size;
        Rect::from_min_size(top_left.clamp(bounds.min, bounds.max - size), size)
    }
}

pub(super) fn dragging(ctx: &Context) -> bool {
    DragAndDrop::has_payload_of_type::<Lift>(ctx)
}

pub(super) fn lifted(ctx: &Context, id: i64) -> bool {
    DragAndDrop::payload::<Lift>(ctx).is_some_and(|lift| lift.task.id == id)
}

pub(super) fn source(response: &egui::Response, task: &Task, row: Rect) {
    list_source(response, task, row, false);
}

pub(super) fn list_source(response: &egui::Response, task: &Task, row: Rect, batch: bool) {
    if response.drag_started_by(PointerButton::Primary)
        && let Some(origin) = response.ctx.input(|input| input.pointer.press_origin())
    {
        DragAndDrop::set_payload(
            &response.ctx,
            Lift {
                batch,
                task: Source {
                    id: task.id,
                    revision: task.revision,
                },
                origin,
                row,
                started: Instant::now(),
            },
        );
        response.ctx.request_repaint();
    }
}

pub(super) fn target(ui: &Ui, rect: Rect, destination: Destination) {
    if dragging(ui.ctx()) && ui.rect_contains_pointer(rect) {
        let rect = rect.intersect(ui.clip_rect());
        ui.data_mut(|data| {
            data.insert_temp(Id::new("plan_drop"), Some(Target { destination, rect }))
        });
    }
}

pub(super) fn scroll(ui: &Ui) {
    if !dragging(ui.ctx()) {
        return;
    }
    let area = ui.clip_rect();
    let Some(pos) = ui
        .input(|input| input.pointer.hover_pos())
        .filter(|p| area.contains(*p))
    else {
        return;
    };
    let edge = 28.;
    let speed = (edge - (pos.y - area.top())).max(0.) - (edge - (area.bottom() - pos.y)).max(0.);
    if speed != 0. {
        let delta = speed * ui.input(|input| input.stable_dt.min(0.04)) * 17.;
        ui.scroll_with_delta_animation(vec2(0., delta), egui::style::ScrollAnimation::none());
        ui.ctx().request_repaint();
    }
}

pub(super) fn request(ui: &Ui, task: &Task, destination: Destination) {
    let request = (
        Source {
            id: task.id,
            revision: task.revision,
        },
        destination,
    );
    ui.data_mut(|data| data.insert_temp(Id::new("task_menu_action"), Some(request)));
}

fn date_actions(ui: &mut Ui, task: &Task) {
    let today = Local::now().date_naive();
    for (label, day) in selection::quick_dates(today) {
        if ui
            .button(format!("{label}     {}", day.format("%m/%d")))
            .clicked()
        {
            request(ui, task, Destination::Date(day));
            ui.close();
        }
    }
    if let Some(day) = task
        .due_day()
        .and_then(parse_day)
        .and_then(|d| d.succ_opt())
        && ui.button("顺延一天").clicked()
    {
        request(ui, task, Destination::Date(day));
        ui.close();
    }
    if task.fields.due.is_some() && ui.button("清除截止日期").clicked() {
        request(ui, task, Destination::NoDate);
        ui.close();
    }
}

pub(super) fn date_menu(button: &egui::Response, task: &Task) {
    let id = button.id.with(("month", task.revision));
    if button.clicked() {
        button.ctx.data_mut(|data| data.remove::<NaiveDate>(id));
    }
    egui::Popup::from_toggle_button_response(button)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .frame(
            card()
                .inner_margin(Margin::same(12))
                .shadow(button.ctx.style().visuals.popup_shadow),
        )
        .show(|ui| {
            ui.set_width(272.);
            let today = Local::now().date_naive();
            let due = task.due_day().and_then(parse_day);
            ui.spacing_mut().item_spacing = vec2(5., 5.);
            ui.horizontal(|ui| {
                for (label, day) in selection::quick_dates(today) {
                    let selected = Some(day) == due;
                    let (rect, action) = ui.allocate_exact_size(vec2(64., 47.), Sense::click());
                    let color = if selected || action.hovered() {
                        palette().accent
                    } else {
                        palette().ink
                    };
                    ui.painter().rect_filled(
                        rect,
                        7,
                        if selected || action.hovered() {
                            palette().selected
                        } else {
                            palette().side
                        },
                    );
                    ui.painter().text(
                        rect.center() - vec2(0., 9.),
                        Align2::CENTER_CENTER,
                        label,
                        FontId::proportional(13.),
                        color,
                    );
                    ui.painter().text(
                        rect.center() + vec2(0., 10.),
                        Align2::CENTER_CENTER,
                        day.format("%m/%d"),
                        FontId::proportional(11.),
                        palette().muted,
                    );
                    if action.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                        request(ui, task, Destination::Date(day));
                        ui.close();
                    }
                }
            });
            ui.add_space(5.);
            let day = ui
                .data(|d| d.get_temp::<NaiveDate>(id))
                .or(due)
                .unwrap_or(today);
            let mut calendar = Calendar::new(day);
            if let Some(day) = calendar.show_month(ui, today, calendar::MonthContent::Picker) {
                request(ui, task, Destination::Date(day));
                ui.close();
            }
            if calendar.selected() != day {
                ui.data_mut(|d| d.insert_temp(id, calendar.selected()));
            }
            if let Some(day) = due {
                ui.separator();
                ui.horizontal(|ui| {
                    if let Some(next) = day.succ_opt()
                        && ui.button("顺延一天").clicked()
                    {
                        request(ui, task, Destination::Date(next));
                        ui.close();
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(Button::new("清除日期").frame(false)).clicked() {
                            request(ui, task, Destination::NoDate);
                            ui.close();
                        }
                    });
                });
            }
        });
}

fn menu_contents(ui: &mut Ui, task: &Task) {
    if ui
        .button(if task.fields.pinned {
            "取消置顶"
        } else {
            "置顶"
        })
        .clicked()
    {
        request(ui, task, Destination::Pin(!task.fields.pinned));
        ui.close();
    }
    if !task.completed() && ui.button("开始专注").clicked() {
        request(ui, task, Destination::Focus);
        ui.close();
    }
    if ui
        .button("复制为新任务")
        .on_hover_text("保留项目、排期、标签和备注，保存后创建")
        .clicked()
    {
        request(ui, task, Destination::Duplicate);
        ui.close();
    }
    ui.menu_button("优先级", |ui| {
        for level in 1..=4 {
            if ui
                .selectable_label(level == task.fields.priority, priority_name(level))
                .clicked()
            {
                request(ui, task, Destination::Priority(level));
                ui.close();
            }
        }
    });
    ui.separator();
    date_actions(ui, task);
    ui.separator();
    if ui
        .button(if task.completed() {
            "恢复待办"
        } else {
            "标记完成"
        })
        .clicked()
    {
        request(ui, task, Destination::Complete(!task.completed()));
        ui.close();
    }
    ui.separator();
    delete_menu_item(ui, task);
}

pub(super) fn delete_menu_item(ui: &mut Ui, task: &Task) {
    if ui
        .button(RichText::new("删除任务").color(palette().danger))
        .clicked()
    {
        request(ui, task, Destination::Delete);
        ui.close();
    }
}

pub(super) fn row_options(
    ui: &mut Ui,
    task: &Task,
    project: &Project,
    neighbors: [Option<i64>; 2],
) {
    if !project.stages.is_empty() {
        ui.menu_button("修改状态", |ui| {
            if let Some(dest) = stages::choose(ui, project, Some(task.status())) {
                request(ui, task, dest);
            }
        });
    }
    if neighbors.iter().any(Option::is_some) {
        ui.menu_button("组内排序", |ui| {
            for (below, label, neighbor) in [
                (false, "上移一项", neighbors[0]),
                (true, "下移一项", neighbors[1]),
            ] {
                if ui
                    .add_enabled(neighbor.is_some(), Button::new(label))
                    .clicked()
                {
                    request(
                        ui,
                        task,
                        Destination::Row(neighbor.expect("enabled move"), below),
                    );
                    ui.close();
                }
            }
        });
    }
    menu_contents(ui, task);
}

pub(super) fn shortcuts(response: &egui::Response, task: &Task) {
    response.context_menu(|ui| menu_contents(ui, task));
}

// Calendar moves preserve both the time of day and the length of an existing range.
fn move_date(task: &Task, day: NaiveDate, patch: &mut TaskPatch) -> Option<String> {
    let old_due = match task.fields.due.as_deref() {
        Some(due) => Some(parse_day(due.get(..10)?)?),
        None => None,
    };
    if old_due == Some(day) {
        return None;
    }
    let suffix = task
        .fields
        .due
        .as_deref()
        .and_then(|d| d.get(10..))
        .unwrap_or_default();
    patch.due = Some(Some(format!("{day}{suffix}")));
    let mut label = day.format("%m月%d日").to_string();
    if let Some(start) = task.fields.start_date.as_deref().and_then(parse_day) {
        let shifted = match old_due {
            Some(end) => day.checked_sub_signed(end - start)?,
            None => start.min(day),
        };
        if !(0..=9999).contains(&shifted.year()) {
            return None;
        }
        if shifted != start {
            patch.start_date = Some(Some(shifted.to_string()));
            label = format!("{} – {}", shifted.format("%m月%d日"), label);
        }
    }
    Some(format!("移到 {label}"))
}

pub(super) fn patch_for(
    task: &Task,
    dest: &Destination,
    today: NaiveDate,
    projects: &[Project],
) -> Option<(TaskPatch, String)> {
    let mut patch = TaskPatch {
        expected_revision: Some(task.revision),
        ..Default::default()
    };
    let message = match dest {
        Destination::Stage(id, name) if task.fields.project_id == *id && task.status() != name => {
            patch.set_status(name);
            format!("状态改为「{name}」")
        }
        Destination::Date(day) => move_date(task, *day, &mut patch)?,
        Destination::Priority(level) if *level != task.fields.priority => {
            patch.priority = Some(*level);
            format!("优先级 · {}", priority_name(*level))
        }
        Destination::Project(id) if *id != task.fields.project_id => {
            let project = projects.iter().find(|p| p.id == *id)?;
            patch.project_id = Some(*id);
            if task.fields.stage.is_some() {
                format!("移到「{}」并清空中间状态", project_label(project))
            } else {
                format!("移到「{}」", project_label(project))
            }
        }
        Destination::Label(name) if !task.fields.labels.contains(name) => {
            let mut labels = task.fields.labels.clone();
            labels.push(name.clone());
            patch.labels = Some(labels);
            format!("添加标签 #{name}")
        }
        Destination::Pin(value) if *value != task.fields.pinned => {
            patch.pinned = Some(*value);
            if *value {
                "置顶任务"
            } else {
                "取消置顶"
            }
            .into()
        }
        Destination::Complete(value) if *value != task.completed() => {
            patch.completed = Some(*value);
            if *value {
                "标记完成"
            } else {
                "恢复待办"
            }
            .into()
        }
        Destination::NoDate if task.fields.due.is_some() => {
            patch.due = Some(None);
            "清除截止日期".into()
        }
        Destination::Quadrant(index) => {
            let old = dashboard::quadrant(task, &today.to_string());
            if old == *index {
                return None;
            }
            let mut details = Vec::new();
            if old / 2 != index / 2 {
                patch.priority = Some(if *index < 2 { 1 } else { 3 });
                details.push(
                    if *index < 2 {
                        "高优先级"
                    } else {
                        "低优先级"
                    }
                    .to_owned(),
                );
            }
            if old % 2 != index % 2 {
                let day = if index % 2 == 0 {
                    today
                } else {
                    today.succ_opt()?
                };
                details.push(move_date(task, day, &mut patch)?);
            }
            details.join(" · ")
        }
        _ => return None,
    };
    Some((patch, message))
}

fn reorder(app: &PlanApp, task: &Task, other: i64, below: bool) -> Vec<OrderChange> {
    let snapshot = &app.snapshot;
    let group = |t: &Task| dashboard::group(t, &app.today, &app.last_day);
    let section = group(task);
    let mut ids: Vec<i64> = app
        .visible_rows
        .iter()
        .map(|&i| &snapshot.tasks[i])
        .filter(|t| group(t) == section)
        .map(|t| t.id)
        .collect();
    let Some(from) = ids.iter().position(|&id| id == task.id) else {
        return Vec::new();
    };
    ids.remove(from);
    let Some(at) = ids.iter().position(|&id| id == other) else {
        return Vec::new();
    };
    let at = at + usize::from(below);
    if from == at {
        return Vec::new();
    }
    ids.insert(at, task.id);
    crate::store::reorder_group(snapshot, app.sort, &app.today, &app.last_day, section, &ids)
}

impl PlanApp {
    fn selected_example(&self, dest: &Destination) -> Option<String> {
        let today = Local::now().date_naive();
        self.visible_rows
            .iter()
            .map(|&i| &self.snapshot.tasks[i])
            .filter(|task| self.selection.contains(task.id))
            .find_map(|task| {
                patch_for(task, dest, today, &self.snapshot.projects).map(|(_, text)| text)
            })
    }

    pub(super) fn drop_bar(&self, ui: &mut Ui) -> bool {
        let Some(lift) = DragAndDrop::payload::<Lift>(ui.ctx()) else {
            return false;
        };
        let Some(task) = self
            .snapshot
            .tasks
            .iter()
            .find(|task| task.id == lift.task.id)
        else {
            return false;
        };
        let today = Local::now().date_naive();
        let (pin, complete) = if lift.batch {
            (
                self.selected_tasks().any(|t| !t.fields.pinned),
                self.complete_selection(),
            )
        } else {
            (!task.fields.pinned, !task.completed())
        };
        let items = [
            (if pin { "置顶" } else { "取消置顶" }, Destination::Pin(pin)),
            ("今天", Destination::Date(today)),
            ("明天", Destination::Date(today.succ_opt().unwrap())),
            ("无日期", Destination::NoDate),
            (
                if complete { "完成" } else { "恢复" },
                Destination::Complete(complete),
            ),
        ];
        let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 42.), Sense::hover());
        let w = (bar.width() + 4.) / items.len() as f32;
        for (i, (title, dest)) in items.into_iter().enumerate() {
            let rect = Rect::from_min_size(bar.min + vec2(i as f32 * w, 0.), vec2(w - 4., 42.));
            let active = if lift.batch {
                self.selected_example(&dest).is_some()
            } else {
                patch_for(task, &dest, today, &self.snapshot.projects).is_some()
            };
            ui.painter().rect_filled(
                rect,
                8,
                if active {
                    palette().selected
                } else {
                    palette().side
                },
            );
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                title,
                FontId::proportional(12.),
                if active {
                    palette().accent
                } else {
                    palette().muted
                },
            );
            if active {
                target(ui, rect, dest);
            }
        }
        true
    }

    pub(super) fn has_unsaved(&self, id: i64) -> bool {
        self.task_drafts.contains_key(&id)
            || self.edited_task_id() == Some(id) && self.editor.as_ref().is_some_and(|d| d.dirty)
    }

    pub(super) fn apply_actions(&mut self, changes: Vec<(i64, TaskPatch)>, message: String) {
        if changes.is_empty() {
            self.motion.notify("所选任务已经是这个状态".into(), None);
            return;
        }
        self.move_task(Change::Batch(changes), Pending::Drop(message));
    }

    fn conflicts_with_draft(&self, change: &Change) -> bool {
        match change {
            Change::Move(id, _) => self.has_unsaved(*id),
            Change::Batch(items) => items.iter().any(|(id, _)| self.has_unsaved(*id)),
            _ => false,
        }
    }

    fn move_task(&mut self, change: Change, pending: Pending) {
        if self.conflicts_with_draft(&change) {
            self.motion.notify("请先保存相关任务的草稿".into(), None);
            return;
        }
        if let Change::Move(id, patch) = &change
            && self.view == View::Calendar
            && let Some(Some(due)) = &patch.due
            && self
                .snapshot
                .tasks
                .iter()
                .any(|t| t.id == *id && t.fields.due.as_ref() != Some(due))
        {
            self.motion.follow_date = due.get(..10).and_then(parse_day);
        }
        self.submit(change);
        if self.busy {
            self.motion.pending = Some(pending);
        }
    }

    pub(super) fn moved(&mut self, undo: Box<Change>) {
        if let Change::Batch(items) = undo.as_ref()
            && let Some(id) = self.edited_task_id()
            && items.iter().any(|(item, _)| *item == id)
            && !self.has_unsaved(id)
        {
            self.editor = None;
        }
        if let Change::Move(id, patch) = undo.as_ref() {
            if self.edited_task_id() == Some(*id) && !self.has_unsaved(*id) {
                self.editor = None;
            }
            if let Some(date) = self.motion.follow_date.take()
                && self
                    .snapshot
                    .tasks
                    .iter()
                    .any(|task| task.id == *id && Some(task.revision) == patch.expected_revision)
            {
                self.calendar.select(date);
            }
        }
        if matches!(*undo, Change::Reorder(_)) {
            self.sort = Sort::Manual;
            self.refresh_rows();
        }
        match self.motion.pending.take().expect("move feedback") {
            Pending::Drop(message) => self.motion.notify(message, Some(undo)),
            Pending::Undo => self.motion.notify("已撤销".into(), None),
        }
    }

    pub(super) fn drag_interactions(&mut self, ctx: &Context) {
        let target = ctx
            .data_mut(|d| d.remove_temp::<Option<Target>>(Id::new("plan_drop")))
            .flatten();
        let menu = ctx
            .data_mut(|d| {
                d.remove_temp::<Option<(Source, Destination)>>(Id::new("task_menu_action"))
            })
            .flatten();
        if !self.ready
            || self.busy
            || self.overlay_open()
            || self.keymap.is_open()
            || !ctx.input(|i| i.focused)
        {
            DragAndDrop::clear_payload(ctx);
            return;
        }
        if let Some((source, dest)) = menu {
            self.drop_on(
                ctx,
                source,
                Some(Target {
                    destination: dest,
                    rect: Rect::NOTHING,
                }),
                None,
                false,
            );
        } else if let Some(lift) = DragAndDrop::payload::<Lift>(ctx) {
            let released = ctx.input(|i| i.pointer.button_released(PointerButton::Primary));
            if lift.batch && !self.selection.contains(lift.task.id) {
                DragAndDrop::clear_payload(ctx);
                self.motion
                    .notify("选择已变化，请重新选择任务".into(), None);
                return;
            }
            self.drop_on(
                ctx,
                lift.task,
                target,
                (!released).then_some(&lift),
                lift.batch,
            );
            if released {
                DragAndDrop::clear_payload(ctx);
            }
        } else {
            self.move_notice(ctx);
        }
    }

    fn drop_on(
        &mut self,
        ctx: &Context,
        source: Source,
        target: Option<Target>,
        lift: Option<&Lift>,
        batch: bool,
    ) {
        let Some(task) = self
            .snapshot
            .tasks
            .iter()
            .find(|t| t.id == source.id && t.revision == source.revision)
        else {
            DragAndDrop::clear_payload(ctx);
            self.motion.notify("任务已更新，请重新拖动".into(), None);
            return;
        };
        if matches!(
            target.as_ref().map(|t| &t.destination),
            Some(Destination::Delete)
        ) {
            if self.has_unsaved(task.id) {
                self.motion
                    .notify("此任务有未保存的修改，请先保存或放弃修改".into(), None);
            } else {
                self.delete_target = Some(Box::new(task.clone()));
            }
            ctx.request_repaint();
            return;
        }
        if matches!(
            target.as_ref().map(|t| &t.destination),
            Some(Destination::Duplicate)
        ) {
            if self.new_draft.is_some()
                || self
                    .editor
                    .as_ref()
                    .is_some_and(|d| d.original.is_none() && d.dirty)
            {
                self.motion
                    .notify("还有未保存的新任务，请先保存或放弃草稿".into(), None);
                return;
            }
            if self.has_unsaved(task.id) {
                self.motion
                    .notify("请先保存此任务的修改，再复制".into(), None);
                return;
            }
            let draft = Draft::duplicate(task);
            self.close_editor();
            self.selection.clear();
            self.editor = Some(draft);
            ctx.request_repaint();
            return;
        }
        if matches!(
            target.as_ref().map(|t| &t.destination),
            Some(Destination::Focus)
        ) {
            if !self.activity.start_task(&self.database, &task.fields.title) {
                self.motion
                    .notify("已有专注计时，请先结束并记录".into(), None);
            }
            self.select_view(View::Focus);
            ctx.request_repaint();
            return;
        }
        let mut message = None;
        let mut change = None;
        let mut insertion = None;
        if let Some(zone) = &target {
            if batch {
                if !matches!(zone.destination, Destination::Row(..)) {
                    if lift.is_none() {
                        let changes = self.selected_changes(&zone.destination);
                        let text = format!("已更新 {} 项任务", changes.len());
                        self.apply_actions(changes, text);
                        ctx.request_repaint();
                        return;
                    }
                    message = match &zone.destination {
                        Destination::Date(day)
                            if self.selected_example(&zone.destination).is_some() =>
                        {
                            Some(format!("截止日改为 {}", day.format("%m月%d日")))
                        }
                        dest => self.selected_example(dest),
                    };
                }
            } else {
                match &zone.destination {
                    Destination::Row(other, below) if *other != task.id => {
                        let same_group = self.visible_rows.iter().any(|&i| {
                            let t = &self.snapshot.tasks[i];
                            t.id == *other
                                && dashboard::group(t, &self.today, &self.last_day)
                                    == dashboard::group(task, &self.today, &self.last_day)
                        });
                        if same_group {
                            insertion = Some(if *below {
                                zone.rect.bottom()
                            } else {
                                zone.rect.top()
                            });
                            message = Some("调整组内顺序".to_owned());
                            if lift.is_none() {
                                let edits = reorder(self, task, *other, *below);
                                if !edits.is_empty() {
                                    change = Some(Change::Reorder(edits));
                                }
                            }
                        }
                    }
                    destination => {
                        if let Some((patch, text)) = patch_for(
                            task,
                            destination,
                            Local::now().date_naive(),
                            &self.snapshot.projects,
                        ) {
                            message = Some(text);
                            change = Some(Change::Move(task.id, patch));
                        }
                    }
                }
            }
        }
        let Some(lift) = lift else {
            if let (Some(change), Some(message)) = (change, message) {
                self.move_task(change, Pending::Drop(message));
                if self.busy {
                    ctx.data_mut(|data| {
                        data.insert_temp(Id::new("landed_task"), (source.id, Instant::now()))
                    });
                }
                ctx.request_repaint();
            }
            return;
        };
        let Some(pos) = ctx.pointer_hover_pos() else {
            return;
        };
        ctx.set_cursor_icon(CursorIcon::Grabbing);
        let paint = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Tooltip,
            Id::new("task_drag"),
        ));
        let bounds = ctx.content_rect();
        let card = lift.card(pos, bounds, self.board);
        let progress = if ctx.style().animation_time == 0. {
            1.
        } else {
            (lift.started.elapsed().as_secs_f32() / 0.115).min(1.)
        };
        if progress < 1. {
            ctx.request_repaint();
        }
        let elevation = 1. - (1. - progress).powi(3);

        if let (Some(y), Some(zone)) = (insertion, &target) {
            let line = zone.rect.expand2(vec2(10., 0.));
            paint.hline(line.x_range(), y, Stroke::new(2., palette().accent));
            paint.circle_filled(pos2(line.left(), y), 3.5, palette().accent);
            paint.circle_filled(pos2(line.right(), y), 3.5, palette().accent);
        } else if let Some(zone) = &target
            && message.is_some()
        {
            paint.rect_filled(zone.rect, 8, palette().accent.gamma_multiply(0.1));
            paint.rect_stroke(
                zone.rect,
                8,
                Stroke::new(1.6, palette().accent),
                StrokeKind::Inside,
            );
        }

        let shadow = egui::epaint::Shadow {
            offset: [0, (2. + 4. * elevation) as i8],
            blur: (7. + 15. * elevation) as u8,
            spread: 1,
            color: Color32::from_black_alpha(37),
        };
        if batch && self.selection.len() > 1 {
            let back = card
                .shrink2(vec2(7., 0.))
                .translate(vec2(0., 5. * elevation));
            paint.rect(
                back,
                9,
                palette().surface,
                Stroke::new(1., palette().border),
                StrokeKind::Inside,
            );
        }
        paint.add(shadow.as_shape(card, 10));
        paint.rect_filled(card, 10, palette().surface.gamma_multiply(0.95));
        paint.rect_stroke(
            card,
            10,
            Stroke::new(1., Color32::from_black_alpha(16)),
            StrokeKind::Inside,
        );
        if self.board {
            paint_check(&paint, task, card.min + vec2(21., 23.), false);
            self.paint_board_content(&paint, card, task, false);
        } else {
            paint_task_contents(
                &paint,
                card.shrink2(vec2(5., 1.)),
                task,
                self.task_project(task),
                &self.today,
                RowDetails {
                    draft: self.has_unsaved(task.id),
                    project_view: matches!(self.view, View::Project(_)),
                },
                false,
            );
        }
        if batch {
            let hint = message.unwrap_or_else(|| "拖到日期、项目或标签".into());
            message = Some(format!("已选 {} 项  ·  {hint}", self.selection.len()));
        }
        if insertion.is_none()
            && let Some(text) = message
        {
            let font = FontId::proportional(12.);
            let label = paint.layout_no_wrap(text, font, palette().on_accent);
            let size = vec2((label.size().x + 20.).min(card.width()), 25.);
            let y = if card.top() > bounds.top() + 34. {
                card.top() - 32.
            } else {
                card.bottom() + 7.
            };
            let x = (pos.x - size.x / 2.).clamp(card.left(), card.right() - size.x);
            let badge = Rect::from_min_size(pos2(x, y), size);
            paint.rect_filled(badge, 8, palette().accent);
            paint.with_clip_rect(badge.shrink(3.)).galley(
                badge.min + vec2(10., (size.y - label.size().y) / 2.),
                label,
                palette().on_accent,
            );
        }
    }

    fn move_notice(&mut self, ctx: &Context) {
        let Some(notice) = &self.motion.notice else {
            return;
        };
        let now = Instant::now();
        if now >= notice.until {
            self.motion.notice = None;
            return;
        }
        if notice.undo.is_some()
            && matches!(
                self.view,
                View::Memos | View::Focus | View::Habits | View::Summary
            )
        {
            return;
        }
        ctx.request_repaint_after(notice.until - now);
        let mut undo = false;
        let mut show = None;
        egui::Area::new(Id::new("move_notice"))
            .order(egui::Order::Foreground)
            .anchor(Align2::CENTER_BOTTOM, vec2(0., -20.))
            .movable(false)
            .show(ctx, |ui| {
                Frame::new()
                    .corner_radius(10)
                    .fill(palette().ink)
                    .inner_margin(Margin::symmetric(14, 8))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.set_max_width(400.);
                            ui.label(RichText::new(&notice.message).color(palette().surface));
                            if let Some(id) = notice.task
                                && ui.button("查看").clicked()
                            {
                                show = Some(id);
                            }
                            if notice
                                .undo
                                .as_deref()
                                .is_some_and(|change| self.conflicts_with_draft(change))
                            {
                                ui.label(
                                    RichText::new("有未保存的草稿，暂不能撤销")
                                        .color(palette().surface)
                                        .size(12.),
                                );
                            } else if notice.undo.is_some() {
                                undo = ui.button("撤销").on_hover_text("Ctrl+Z").clicked()
                                    || (!ctx.wants_keyboard_input()
                                        && ctx.input_mut(|i| {
                                            i.consume_key(egui::Modifiers::COMMAND, Key::Z)
                                        }));
                            }
                        });
                    });
            });
        if let Some(id) = show {
            self.motion.notice = None;
            if let Some(i) = self.snapshot.tasks.iter().position(|t| t.id == id) {
                self.reveal_task(ctx, i);
            } else {
                self.motion.notify("任务已被删除".into(), None);
            }
        }
        if undo && let Some(change) = self.motion.notice.take().and_then(|n| n.undo) {
            self.move_task(*change, Pending::Undo);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floating_row_follows_the_grab_point_and_stays_inside_the_window() {
        let bounds = Rect::from_min_size(pos2(0., 0.), vec2(1060., 715.));
        let row = Rect::from_min_size(pos2(270., 180.), vec2(462., task_row_height()));
        for origin in [
            row.center(),
            row.min + vec2(6., 9.),
            row.max - vec2(13., 6.),
        ] {
            let lift = Lift {
                batch: false,
                task: Source { id: 3, revision: 1 },
                origin,
                row,
                started: Instant::now(),
            };
            let delta = vec2(70., 85.);
            let card = lift.card(origin + delta, bounds, false);
            assert_eq!(card.size(), row.size());
            let board_row = Rect::from_min_size(row.min, vec2(225., 122.));
            let board = Lift {
                row: board_row,
                origin: board_row.center(),
                ..lift
            };
            let floating = board.card(board.origin + delta, bounds, true);
            assert_eq!(floating.size(), board_row.size());
            assert_eq!(floating.center(), board.origin + delta);
            assert!((card.min - (row.min + delta)).length() < 0.01);
            assert!(bounds.contains_rect(lift.card(bounds.min, bounds, false)));
            assert!(bounds.contains_rect(lift.card(bounds.max, bounds, false)));
        }
    }

    fn example() -> Task {
        Task {
            id: 10,
            fields: TaskFields {
                start_date: Some("2026-12-20".into()),
                due: Some("2026-12-22T14:30:00".into()),
                priority: 2,
                ..Default::default()
            },
            completed_at: None,
            created_at: String::new(),
            updated_at: String::new(),
            revision: 5,
        }
    }

    #[test]
    fn dropping_on_a_status_only_affects_the_current_project() {
        let mut task = example();
        task.fields.project_id = 3;
        let today = NaiveDate::from_ymd_opt(2026, 12, 23).unwrap();
        let destination = Destination::Stage(3, "待上线".into());
        assert!(patch_for(&task, &Destination::Stage(2, "待上线".into()), today, &[]).is_none());
        let (patch, _) = patch_for(&task, &destination, today, &[]).unwrap();
        assert_eq!(patch.stage, Some(Some("待上线".into())));
        assert_eq!(patch.completed, Some(false));
        task.fields.stage = Some("待上线".into());
        assert!(patch_for(&task, &destination, today, &[]).is_none());
        assert!(stages::matches_filter(
            View::Project(3),
            None,
            &task,
            "",
            ""
        ));
        assert!(stages::matches_filter(
            View::Project(3),
            Some("待上线"),
            &task,
            "",
            ""
        ));
        assert!(!stages::matches_filter(
            View::Project(3),
            Some("待完成"),
            &task,
            "",
            ""
        ));
        assert!(!stages::matches_filter(
            View::Project(2),
            Some("待上线"),
            &task,
            "",
            ""
        ));
        task.completed_at = Some("2026-12-23T09:00:00Z".into());
        assert!(!stages::matches_filter(
            View::Project(3),
            None,
            &task,
            "",
            ""
        ));
        assert!(stages::matches_filter(
            View::Project(3),
            Some("已完成"),
            &task,
            "",
            ""
        ));
    }

    #[test]
    fn dropping_across_the_year_keeps_time_and_duration() {
        let task = example();
        let day = NaiveDate::from_ymd_opt(2027, 1, 2).unwrap();
        let (patch, _) = patch_for(&task, &Destination::Date(day), day, &[]).unwrap();
        assert_eq!(patch.due, Some(Some("2027-01-02T14:30:00".into())));
        assert_eq!(patch.start_date, Some(Some("2026-12-31".into())));
        assert_eq!(patch.expected_revision, Some(5));
        assert_eq!(patch.priority, None);
    }

    #[test]
    fn matrix_moves_only_change_the_axes_that_were_crossed() {
        let task = example();
        let today = NaiveDate::from_ymd_opt(2026, 12, 22).unwrap();
        assert!(patch_for(&task, &Destination::Quadrant(0), today, &[]).is_none());
        let (lower, _) = patch_for(&task, &Destination::Quadrant(2), today, &[]).unwrap();
        assert_eq!(lower.priority, Some(3));
        assert_eq!(lower.due, None);
        let (later, _) = patch_for(&task, &Destination::Quadrant(1), today, &[]).unwrap();
        assert_eq!(later.priority, None);
        assert_eq!(later.due, Some(Some("2026-12-23T14:30:00".into())));
    }
}
