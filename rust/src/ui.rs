use std::{
    collections::HashMap,
    fs,
    path::PathBuf,
    sync::{
        OnceLock,
        mpsc::{Receiver, Sender},
    },
};

use chrono::{Datelike, Local, NaiveDate};
use eframe::egui::{
    self, Align, Align2, Button, Color32, Context, FontData, FontDefinitions, FontFamily, FontId,
    Frame, Key, Layout, Margin, Rect, RichText, Sense, Stroke, TextEdit, Ui, pos2, vec2,
};

pub(crate) mod appearance;
mod art;
mod board;
mod rich;
use appearance::palette;
mod activity;
mod calendar;
mod capture;
mod connections;
mod dashboard;
mod drag;
mod drawer;
mod finder;
mod selection;
use drag::Destination;
mod gantt;
mod ime;
mod memos;
mod navigation;
mod notifications;
pub(crate) mod shortcuts;
mod stages;
mod style;
mod wallpaper;
mod weixin;
mod window;

use calendar::{Calendar, CalendarAction, CalendarTasks, CalendarView, WeekAgenda, parse_day};
use gantt::Gantt;
use ime::ImeInput;
use memos::Memos;
use shortcuts::{Action as Shortcut, Shortcuts};
use style::{
    Icon, NavGlyph, card, icon_button, nav_item, page_frame, page_heading, paint_icon,
    primary_button, text_line,
};

use crate::{
    store::{INBOX_ID, Project, Snapshot, Task, TaskFields, normalize_due},
    worker::{self, Change, Event, Outcome, ScheduleEdit},
};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum View {
    Today,
    Week,
    Summary,
    Matrix,
    Focus,
    Habits,
    Calendar,
    Gantt,
    Memos,
    Open,
    Completed,
    Project(i64),
}

impl View {
    fn project(self) -> i64 {
        match self {
            Self::Project(id) => id,
            _ => INBOX_ID,
        }
    }

    fn title(self, projects: &[Project]) -> &str {
        match self {
            Self::Today => "今天",
            Self::Calendar => "日历",
            Self::Gantt => "甘特图",
            Self::Memos => "备忘录",
            Self::Open => "全部待办",
            Self::Week => "近 7 天",
            Self::Summary => "摘要",
            Self::Matrix => "四象限",
            Self::Focus => "专注",
            Self::Habits => "习惯",
            Self::Completed => "已完成",
            Self::Project(id) => projects
                .iter()
                .find(|project| project.id == id)
                .map_or("项目", |project| project.name.as_str()),
        }
    }

    fn is_list(self) -> bool {
        matches!(
            self,
            Self::Today | Self::Week | Self::Open | Self::Completed | Self::Project(_)
        )
    }

    fn matches(self, task: &Task, today: &str, last_day: &str) -> bool {
        match self {
            Self::Completed => task.completed(),
            Self::Today => !task.completed() && task.due_day().is_some_and(|due| due <= today),
            Self::Week => !task.completed() && task.due_day().is_some_and(|due| due <= last_day),
            Self::Matrix => !task.completed(),
            Self::Calendar
            | Self::Gantt
            | Self::Memos
            | Self::Summary
            | Self::Focus
            | Self::Habits => false,
            Self::Open => !task.completed(),
            Self::Project(id) => !task.completed() && task.fields.project_id == id,
        }
    }
}

#[derive(Clone, Copy)]
enum DateField {
    Start,
    Due,
}

struct Draft {
    original: Option<Box<Task>>,
    fields: TaskFields,
    start: String,
    due: String,
    labels: String,
    dirty: bool,
    focus_title: bool,
    preview: bool,
    live: rich::live::Live,
    show_dates: bool,
    date_picker: Option<(DateField, Calendar)>,
}

// Hide zero seconds in a local, normalized timestamp without dropping precision or an offset.
fn editable_due(value: &str) -> String {
    if value.len() == 19 && value.as_bytes()[10] == b'T' && value.ends_with(":00") {
        value[..16].replace('T', " ")
    } else {
        value.to_owned()
    }
}

impl Draft {
    fn new(project_id: i64, due: String) -> Self {
        Self {
            original: None,
            fields: TaskFields {
                project_id,
                ..TaskFields::default()
            },
            start: String::new(),
            due,
            labels: String::new(),
            dirty: false,
            focus_title: true,
            preview: false,
            live: Default::default(),
            show_dates: false,
            date_picker: None,
        }
    }

    fn edit(task: &Task) -> Self {
        Self {
            original: Some(Box::new(task.clone())),
            fields: task.fields.clone(),
            start: task.fields.start_date.clone().unwrap_or_default(),
            due: task
                .fields
                .due
                .as_deref()
                .map(editable_due)
                .unwrap_or_default(),
            labels: task.fields.labels.join(", "),
            dirty: false,
            focus_title: false,
            preview: !task.fields.notes.is_empty(),
            live: Default::default(),
            show_dates: false,
            date_picker: None,
        }
    }

    fn duplicate(task: &Task) -> Self {
        let mut draft = Self::edit(task);
        draft.original = None;
        draft.dirty = true;
        draft.focus_title = true;
        if draft.fields.title.chars().count() <= 1020 {
            draft.fields.title.push_str("（副本）");
        }
        draft
    }

    fn target(&self) -> Option<(i64, i64)> {
        self.original.as_ref().map(|t| (t.id, t.revision))
    }

    fn composed_fields(&self) -> TaskFields {
        let mut fields = self.fields.clone();
        let start = self.start.trim();
        fields.start_date = (!start.is_empty()).then(|| start.to_owned());
        let due = self.due.trim();
        fields.due = (!due.is_empty()).then(|| due.to_owned());
        fields.labels = self
            .labels
            .split([',', '，'])
            .map(str::trim)
            .filter(|label| !label.is_empty())
            .map(str::to_owned)
            .collect();
        fields
    }

    fn save(&self) -> Change {
        let fields = self.composed_fields();
        match &self.original {
            Some(original) => Change::EditTask(original.clone(), fields),
            None => Change::CreateTask(fields),
        }
    }
}

struct ProjectDraft {
    id: Option<i64>,
    name: String,
    focus: bool,
}

enum RowAction {
    Open(usize),
    Toggle(usize),
    Reschedule(ScheduleEdit),
}

#[derive(Default)]
struct Counts {
    week: usize,
    overdue: usize,
    open: usize,
    today: usize,
    completed: usize,
}

#[derive(PartialEq)]
enum ExitState {
    Idle,
    Asking,
    Confirmed,
}

pub struct PlanApp {
    exit: ExitState,
    database: PathBuf,
    logo: egui::TextureHandle,
    appearance: appearance::Appearance,
    changes: Sender<Change>,
    events: Receiver<Event>,
    snapshot: Snapshot,
    visible_rows: Vec<usize>,
    counts: Counts,
    last_day: String,
    overview: Calendar,
    preview_day: bool,
    activity: activity::Activity,
    summary: dashboard::Summary,
    sort: drag::Sort,
    motion: drag::Motion,
    drawer: drawer::Drawer,
    settings_drawer: drawer::SettingsDrawer,
    departure: Option<dashboard::Departure>,
    navigation_hidden: bool,
    small_navigation: bool,
    board: bool,
    selection: selection::Selection,
    finder: finder::Finder,
    weixin: weixin::Weixin,
    connections: connections::Connections,
    notifications: notifications::Center,
    last_settings_poll: std::time::Instant,
    on_close: Sender<Option<crate::wechat::Link>>,
    tags: std::collections::BTreeMap<String, usize>,
    view: View,
    calendar: Calendar,
    calendar_view: CalendarView,
    calendar_tasks: CalendarTasks,
    gantt: Gantt,
    memos: Memos,
    search: String,
    focus_search: bool,
    locate: Option<i64>,
    quick_add: Option<(View, String)>,
    parse_capture: bool,
    editor: Option<Draft>,
    delete_target: Option<Box<Task>>,
    task_drafts: HashMap<i64, Draft>,
    new_draft: Option<Draft>,
    editor_save_from: Option<View>,
    copy_from: Option<i64>,
    project_editor: Option<ProjectDraft>,
    stage_editor: Option<stages::Settings>,
    stage_filter: Option<String>,
    status_counts: HashMap<String, usize>,
    keymap: Shortcuts,
    ime: ImeInput,
    error: Option<String>,
    about_open: bool,
    backup_open: bool,
    backup_in_progress: bool,
    backup_status: Option<Result<String, String>>,
    ready: bool,
    busy: bool,
    today: String,
}

impl PlanApp {
    pub fn new(
        context: &Context,
        database: PathBuf,
        icon: &egui::IconData,
        on_close: Sender<Option<crate::wechat::Link>>,
    ) -> std::io::Result<Self> {
        let profile_warning = crate::platform::legacy_warning(&database);
        let appearance = appearance::Appearance::load(context);
        configure_fonts(context);
        let (changes, events) = worker::spawn(database.clone(), context.clone())?;
        let memos = Memos::new(&database);
        let connections = connections::Connections::new(context, &database)?;
        let logo = context.load_texture(
            "plan-logo",
            egui::ColorImage::from_rgba_unmultiplied(
                [icon.width as usize, icon.height as usize],
                &icon.rgba,
            ),
            egui::TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear)),
        );
        Ok(Self {
            notifications: notifications::Center::new(context, &database)?,
            on_close,
            last_settings_poll: std::time::Instant::now(),
            database,
            logo,
            exit: ExitState::Idle,
            appearance,
            changes,
            events,
            snapshot: Snapshot::default(),
            visible_rows: Vec::new(),
            counts: Counts::default(),
            last_day: String::new(),
            preview_day: false,
            overview: Calendar::new(Local::now().date_naive()),
            activity: activity::Activity::default(),
            summary: dashboard::Summary::default(),
            sort: drag::Sort::Manual,
            motion: Default::default(),
            drawer: Default::default(),
            settings_drawer: Default::default(),
            departure: None,
            navigation_hidden: false,
            small_navigation: false,
            board: false,
            selection: Default::default(),
            finder: Default::default(),
            weixin: Default::default(),
            connections,
            tags: Default::default(),
            view: View::Today,
            calendar: Calendar::new(Local::now().date_naive()),
            calendar_view: CalendarView::Month,
            calendar_tasks: CalendarTasks::default(),
            gantt: Gantt::new(Local::now().date_naive()),
            memos,
            search: String::new(),
            focus_search: false,
            locate: None,
            quick_add: None,
            parse_capture: true,
            editor: None,
            delete_target: None,
            task_drafts: HashMap::new(),
            new_draft: None,
            editor_save_from: None,
            copy_from: None,
            project_editor: None,
            stage_editor: None,
            stage_filter: None,
            status_counts: HashMap::new(),
            keymap: Shortcuts::load(),
            ime: ImeInput::new(),
            error: profile_warning,
            about_open: false,
            backup_open: false,
            backup_in_progress: false,
            backup_status: None,
            ready: false,
            busy: false,
            today: today(),
        })
    }

    fn refresh_rows(&mut self) {
        self.selection.clear();
        self.counts = Counts::default();
        self.status_counts.clear();
        if let (View::Project(id), Some(name)) = (self.view, self.stage_filter.as_deref())
            && !self
                .snapshot
                .projects
                .iter()
                .any(|p| p.id == id && stages::choices(p).any(|s| s == name))
        {
            self.stage_filter = None;
        }
        self.last_day = (parse_day(&self.today).unwrap() + chrono::Days::new(6)).to_string();
        self.visible_rows.clear();
        let query = self.search.trim().to_lowercase();
        for (position, task) in self.snapshot.tasks.iter().enumerate() {
            if task.completed() {
                self.counts.completed += 1;
            } else {
                self.counts.open += 1;
                self.counts.overdue +=
                    usize::from(task.due_day().is_some_and(|day| day < self.today.as_str()));
                self.counts.today +=
                    usize::from(View::Today.matches(task, &self.today, &self.last_day));
                self.counts.week +=
                    usize::from(View::Week.matches(task, &self.today, &self.last_day));
            }
            if self.view == View::Project(task.fields.project_id) {
                *self
                    .status_counts
                    .entry(task.status().to_owned())
                    .or_default() += 1;
            }
            let included = if self.board {
                self.view == View::Project(task.fields.project_id)
            } else {
                stages::matches_filter(
                    self.view,
                    self.stage_filter.as_deref(),
                    task,
                    &self.today,
                    &self.last_day,
                )
            };
            if !included {
                continue;
            }
            let matched = match query.strip_prefix('#') {
                Some(tag) => task
                    .fields
                    .labels
                    .iter()
                    .any(|label| label.to_lowercase() == tag),
                None => task.matches_query(&query),
            };
            if matched {
                self.visible_rows.push(position);
            }
        }
        self.sort.sort_rows(
            &self.snapshot,
            &self.today,
            &self.last_day,
            &mut self.visible_rows,
        );
        if self.board {
            let project = self
                .snapshot
                .projects
                .iter()
                .find(|p| self.view == View::Project(p.id))
                .expect("project board");
            board::order(&mut self.visible_rows, project, &self.snapshot.tasks);
        }
    }

    fn poll(&mut self, ctx: &Context) {
        let mut received = false;
        let mut local = false;
        while let Ok(event) = self.events.try_recv() {
            received = true;
            match event {
                Event::Snapshot(snapshot) => {
                    egui::Popup::close_id(ctx, egui::Id::new("postpone_tasks"));
                    self.calendar_tasks = CalendarTasks::index(&snapshot.tasks);
                    if self.gantt.cancel_stale_drag(&snapshot) {
                        self.motion
                            .notify("任务已更新，已取消本次拖动".into(), None);
                    }
                    self.gantt.index(&snapshot);
                    self.tags.clear();
                    for task in snapshot.tasks.iter().filter(|t| !t.completed()) {
                        for tag in &task.fields.labels {
                            *self.tags.entry(tag.clone()).or_default() += 1;
                        }
                    }
                    self.finder.matches = None;
                    self.snapshot = snapshot;
                    self.ready = true;
                    self.refresh_rows();
                }
                Event::Changed(result) => {
                    local = true;
                    self.busy = false;
                    let copy_from = self.copy_from.take();
                    if let Some((view, title)) = self.quick_add.take() {
                        let unchanged = self.view == view && self.search.is_empty();
                        if let Err(error) = result {
                            if unchanged {
                                self.search = title;
                                self.refresh_rows();
                            }
                            self.error = Some(error);
                        } else if let Ok(Outcome::TaskSaved {
                            task_id, due_day, ..
                        }) = result
                        {
                            if unchanged && self.stage_filter.as_deref() == Some(crate::store::DONE)
                            {
                                self.stage_filter = None;
                                self.refresh_rows();
                            }
                            if unchanged && view == View::Completed {
                                self.select_view(View::Open);
                            }
                            if unchanged
                                && self
                                    .visible_rows
                                    .iter()
                                    .any(|&i| self.snapshot.tasks[i].id == task_id)
                            {
                                self.locate = Some(task_id);
                            } else {
                                self.motion.saved(task_id, due_day.as_deref(), true);
                            }
                        }
                        // Quick capture is independent of any open or saved editor draft.
                        continue;
                    }
                    let was_backup = std::mem::take(&mut self.backup_in_progress);
                    match result {
                        Ok(Outcome::Moved(undo)) => {
                            self.moved(undo);
                        }
                        Ok(Outcome::BackupImported(imported)) => {
                            self.backup_status = Some(Ok(imported.to_string()));
                        }
                        Ok(Outcome::BackupExported) => {
                            self.backup_status = Some(Ok("备份文件已导出。".into()));
                        }
                        Ok(Outcome::TaskSaved {
                            task_id,
                            project_id,
                            created,
                            due_day,
                        }) => {
                            let stayed = self.editor_save_from.take() == Some(self.view);
                            let source = copy_from.unwrap_or(task_id);
                            self.task_drafts.remove(&source);
                            if created && copy_from.is_none() {
                                self.new_draft = None;
                            }
                            if self.edited_task_id() == Some(source)
                                || created
                                    && copy_from.is_none()
                                    && self
                                        .editor
                                        .as_ref()
                                        .is_some_and(|draft| draft.original.is_none())
                            {
                                self.editor = None;
                            }
                            if stayed
                                && self.view == View::Calendar
                                && let Some(date) = due_day.as_deref().and_then(parse_day)
                            {
                                self.calendar.select(date);
                            }
                            if stayed && created {
                                if self.stage_filter.as_deref() == Some(crate::store::DONE) {
                                    self.stage_filter = None;
                                }
                                self.search.clear();
                                if self.view == View::Completed
                                    || matches!(self.view, View::Project(id) if id != project_id)
                                {
                                    self.select_view(if project_id == INBOX_ID {
                                        View::Open
                                    } else {
                                        View::Project(project_id)
                                    });
                                }
                                self.refresh_rows();
                            }
                            if stayed && self.view.is_list() {
                                if self
                                    .visible_rows
                                    .iter()
                                    .any(|&i| self.snapshot.tasks[i].id == task_id)
                                {
                                    self.locate = Some(task_id);
                                } else {
                                    self.motion.saved(task_id, due_day.as_deref(), created);
                                }
                            }
                        }
                        Ok(Outcome::TaskDeleted(task_id)) => {
                            self.motion.notify("已删除任务".into(), None);
                            self.task_drafts.remove(&task_id);
                            if self.edited_task_id() == Some(task_id) {
                                self.editor = None;
                            }
                        }
                        Ok(Outcome::Rescheduled { task_id, undo }) => {
                            self.motion.notify("已调整排期".into(), Some(undo));
                            if self.view == View::Gantt
                                && let Some(task) =
                                    self.snapshot.tasks.iter().find(|task| task.id == task_id)
                            {
                                self.gantt.reveal_schedule(task);
                            }
                        }
                        Ok(Outcome::CompletionChanged { undo, task_id }) => {
                            if let Some(exit) = &mut self.departure {
                                exit.start = Some(std::time::Instant::now());
                            }
                            let completed = self
                                .snapshot
                                .tasks
                                .iter()
                                .any(|t| t.id == task_id && t.completed());
                            self.motion.notify(
                                if completed {
                                    "已完成任务"
                                } else {
                                    "已恢复待办"
                                }
                                .into(),
                                Some(undo),
                            );
                        }
                        Ok(Outcome::StagesSaved) => {
                            self.stage_editor = None;
                            self.motion.notify("已保存项目状态".into(), None);
                        }
                        Ok(Outcome::ProjectSaved(project)) => {
                            self.project_editor = None;
                            self.select_view(View::Project(project));
                        }
                        Err(error) if was_backup => self.backup_status = Some(Err(error)),
                        Err(error) if self.stage_editor.is_some() => {
                            self.stage_editor.as_mut().unwrap().error = Some(error)
                        }
                        Err(error) => {
                            self.editor_save_from = None;
                            self.departure = None;
                            self.motion.clear();
                            self.error = Some(error);
                        }
                    }
                }
                Event::Error(error) => {
                    self.departure = None;
                    self.motion.clear();
                    self.quick_add = None;
                    self.copy_from = None;
                    self.ready = false;
                    self.busy = false;
                    self.editor_save_from = None;
                    self.error = Some(error);
                }
            }
        }
        // Snapshot may arrive a frame before the local write receipt.
        if received && self.ready && !self.busy {
            self.sync_editor(local);
        }
    }

    fn sync_editor(&mut self, local: bool) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        let Some(original) = editor.original.as_deref() else {
            return;
        };
        let latest = self.snapshot.tasks.iter().find(|t| t.id == original.id);
        if latest == Some(original) {
            return;
        }
        if editor.dirty {
            editor.date_picker = None;
            editor.show_dates = false;
            return;
        }
        let Some(task) = latest else {
            self.editor = None;
            if !local {
                self.motion.notify("这项任务已在其他地方删除".into(), None);
            }
            return;
        };
        let hidden = match self.view {
            View::Calendar => {
                let due = task.due_day().and_then(parse_day);
                self.calendar.hide_done && task.completed() || due != Some(self.calendar.selected())
            }
            View::Matrix => task.completed(),
            View::Gantt => !self.gantt.shows_task(task),
            View::Project(id) if self.board => task.fields.project_id != id,
            v if v.is_list() => !stages::matches_filter(
                v,
                self.stage_filter.as_deref(),
                task,
                &self.today,
                &self.last_day,
            ),
            _ => false,
        };
        if hidden {
            self.editor = None;
            if !local {
                self.motion
                    .notify("任务已更新，已移出当前列表".into(), None);
            }
        } else {
            let preview = editor.preview;
            *editor = Draft::edit(task);
            editor.preview = preview && !task.fields.notes.is_empty();
            if !local {
                self.motion.notify("任务详情已同步".into(), None);
            }
        }
    }

    fn submit(&mut self, change: Change) {
        if self.ready && !self.busy {
            self.error = None;
            self.departure = match &change {
                Change::SetCompleted(task, true) if self.view.is_list() && !self.board => {
                    self.departure_for(task.id)
                }
                _ => None,
            };
            match self.changes.send(change) {
                Ok(()) => self.busy = true,
                Err(_) => {
                    self.ready = false;
                    self.error = Some("数据库连接已关闭".into());
                }
            }
        }
    }

    fn close_editor(&mut self) {
        if let Some(mut draft) = self.editor.take().filter(|draft| draft.dirty) {
            draft.date_picker = None;
            if let Some((id, _)) = draft.target() {
                self.task_drafts.insert(id, draft);
            } else {
                self.new_draft = Some(draft);
            }
        }
    }

    fn select_view(&mut self, view: View) {
        if self.view != view {
            self.close_editor();
            self.motion.cancel_navigation();
            self.editor_save_from = None;
            self.gantt.cancel_drag();
            self.departure = None;
            self.parse_capture = true;
            self.stage_filter = None;
            self.board = false;
            self.small_navigation = false;
            self.view = view;
            if matches!(view, View::Focus | View::Habits) {
                self.activity.refresh();
            }
            self.search.clear();
            self.refresh_rows();
        }
    }

    fn select_calendar(&mut self, view: CalendarView) {
        self.select_view(View::Calendar);
        if self.calendar_view != view {
            self.close_editor();
            self.motion.cancel_navigation();
            self.calendar_view = view;
        }
    }

    fn new_task(&mut self, ctx: &Context) {
        self.selection.clear();
        if let Some(draft) = self
            .editor
            .as_mut()
            .filter(|draft| draft.original.is_none())
        {
            draft.focus_title = true;
            ctx.request_repaint();
            return;
        }
        self.close_editor();
        if let Some(mut draft) = self.new_draft.take() {
            draft.focus_title = true;
            self.editor = Some(draft);
            ctx.request_repaint();
            return;
        }
        self.editor = Some(self.task_defaults());
        ctx.request_repaint();
    }

    fn task_defaults(&self) -> Draft {
        let due = match self.view {
            View::Today | View::Week => self.today.clone(),
            View::Calendar => self.calendar.selected().to_string(),
            _ => String::new(),
        };
        let project = if self.view == View::Gantt {
            self.gantt.selected_project().unwrap_or(INBOX_ID)
        } else {
            self.view.project()
        };
        let mut draft = Draft::new(project, due);
        if let Some(stage) = self
            .stage_filter
            .as_deref()
            .filter(|s| !matches!(*s, crate::store::PENDING | crate::store::DONE))
        {
            draft.fields.stage = Some(stage.to_owned());
        }
        draft
    }

    fn task_editor(&mut self, ctx: &Context, ui: &mut Ui) {
        let blocked = self.overlay_open() || self.keymap.is_open();
        let Some(editor) = &mut self.editor else {
            return;
        };
        let actions = !self.busy && !blocked && editor.date_picker.is_none();
        let save_shortcut = actions && self.keymap.consume(ctx, Shortcut::SaveTask);
        let insert = actions
            && !self.ime.composing_this_frame()
            && self.keymap.consume(ctx, Shortcut::CodeBlock);
        if insert {
            editor.show_dates = false;
            editor.preview = false;
            editor.focus_title = false;
        }
        let input = rich::live::Options {
            insert,
            composing: !actions || self.ime.composing_this_frame(),
            shortcut: &self.keymap.label(Shortcut::CodeBlock),
            limit: 30_000,
        };
        let mut close = false;
        let mut discard = false;
        let mut change = None;
        let mut reload = false;
        let mut copy_from = None;
        let latest = editor
            .original
            .as_ref()
            .and_then(|t| self.snapshot.tasks.iter().find(|item| item.id == t.id));
        let stale = editor.original.is_some() && editor.original.as_deref() != latest && !self.busy;
        let mut enter_title = false;
        Frame::new()
            .inner_margin(Margin::symmetric(20, 17))
            .show(ui, |ui| {
                if self.busy {
                    ui.disable();
                }
                style::reveal(ui, ("detail", editor.target().map(|v| v.0)));
                let roomy = ui.available_height() >= 630.;
                if roomy {
                    ui.horizontal(|ui| {
                        ui.label(style::heading(
                            if editor.original.is_none() {
                                "新建任务"
                            } else {
                                "任务详情"
                            },
                            18.,
                        ));
                        if editor.dirty {
                            field_label(ui, "未保存");
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            close = icon_button(ui, Icon::Close, "关闭详情 · Esc").clicked();
                            let pin = icon_button(
                                ui,
                                Icon::Pin,
                                if editor.fields.pinned {
                                    "取消置顶"
                                } else {
                                    "置顶任务"
                                },
                            );
                            if editor.fields.pinned {
                                paint_icon(
                                    ui.painter(),
                                    Icon::Pin,
                                    pin.rect.center(),
                                    palette().amber,
                                );
                            }
                            if pin.clicked() {
                                editor.fields.pinned = !editor.fields.pinned;
                                editor.dirty = true;
                            }
                        });
                    });
                    ui.add_space(5.);
                }
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.;
                    if editor.original.is_some() {
                        if let Some(task) = latest {
                            let enabled = !self.busy && !editor.dirty && !stale;
                            let (r, toggle) = ui.allocate_exact_size(
                                vec2(28., 30.),
                                if enabled {
                                    Sense::click()
                                } else {
                                    Sense::hover()
                                },
                            );
                            paint_check(
                                ui.painter(),
                                task,
                                r.center(),
                                enabled && toggle.hovered(),
                            );
                            style::focus_ring(ui, &toggle, r, 7);
                            toggle.widget_info(|| {
                                egui::WidgetInfo::selected(
                                    egui::WidgetType::Checkbox,
                                    enabled,
                                    task.completed(),
                                    "完成任务",
                                )
                            });
                            let hint = if !enabled {
                                "请先保存修改"
                            } else if task.completed() {
                                "恢复待办"
                            } else {
                                "标记完成"
                            };
                            if toggle.on_hover_text(hint).clicked() {
                                change = Some(Change::SetCompleted(
                                    Box::new(task.clone()),
                                    !task.completed(),
                                ));
                            }
                        }
                        ui.separator();
                    }
                    let date = if editor.due.is_empty() {
                        "设置日期".to_string()
                    } else {
                        let label = if editor.due.starts_with(&self.today) {
                            "今天"
                        } else {
                            editor.due.get(5..10).unwrap_or(&editor.due)
                        };
                        if let Some(time) = editor.due.get(11..16) {
                            format!("{label} {time}")
                        } else {
                            label.to_owned()
                        }
                    };
                    if icon_button(ui, Icon::Calendar, "选择截止日期").clicked() {
                        let day = editor
                            .due
                            .get(..10)
                            .and_then(parse_day)
                            .unwrap_or_else(|| Local::now().date_naive());
                        editor.date_picker = Some((DateField::Due, Calendar::new(day)));
                    }
                    if ui
                        .selectable_label(
                            editor.show_dates,
                            RichText::new(date).size(13.).color(palette().ink),
                        )
                        .on_hover_text("编辑日期、时间和提醒")
                        .clicked()
                    {
                        editor.show_dates = !editor.show_dates;
                    }
                    if roomy
                        && ui.available_width() >= 146.
                        && icon_button(ui, Icon::Bell, "设置到期提醒").clicked()
                    {
                        editor.show_dates = !editor.show_dates;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if !roomy {
                            close = icon_button(ui, Icon::Close, "关闭详情 · Esc").clicked();
                        }
                        let before = editor.fields.priority;
                        let ink = match before {
                            1 => palette().danger,
                            2 => palette().amber,
                            3 => palette().accent,
                            _ => palette().muted,
                        };
                        egui::ComboBox::from_id_salt("priority")
                            .width(if roomy { 100. } else { 75. })
                            .selected_text(
                                RichText::new(if before == 4 {
                                    "优先级".to_owned()
                                } else if roomy {
                                    format!("{}优先级", priority_name(before))
                                } else {
                                    priority_name(before).to_owned()
                                })
                                .color(ink),
                            )
                            .show_ui(ui, |ui| {
                                for n in [1, 2, 3, 4] {
                                    ui.selectable_value(
                                        &mut editor.fields.priority,
                                        n,
                                        priority_name(n),
                                    );
                                }
                            });
                        editor.dirty |= before != editor.fields.priority;
                    });
                });
                ui.separator();
                let project = self
                    .snapshot
                    .projects
                    .iter()
                    .find(|p| p.id == editor.fields.project_id)
                    .expect("task project");
                let invalid_stage = editor
                    .fields
                    .stage
                    .as_ref()
                    .is_some_and(|name| !project.stages.contains(name));
                // The bottom command row stays reachable even when dates, a
                // conflict warning and a long title are all visible together.
                let body_height = (ui.available_height() - 63.).max(60.);
                egui::ScrollArea::vertical()
                    .id_salt(("task_fields", editor.target()))
                    .max_height(body_height)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if invalid_stage {
                            ui.colored_label(palette().amber, "原状态已变更，请重新选择状态。");
                        }
                        if stale {
                            Frame::new()
                                .fill(palette().amber_bg)
                                .corner_radius(7)
                                .inner_margin(8)
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.colored_label(
                                        palette().amber,
                                        if latest.is_some() {
                                            "原任务已更新，你的草稿已保留。"
                                        } else {
                                            "原任务已删除，你的草稿已保留。"
                                        },
                                    );
                                    if let Some(task) = latest {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(format!(
                                                    "最新标题 · {}",
                                                    task.fields.title
                                                ))
                                                .size(12.),
                                            )
                                            .truncate(),
                                        );
                                    }
                                    ui.horizontal(|ui| {
                                        let button = ui.small_button("放弃草稿…");
                                        egui::Popup::menu(&button).show(|ui| {
                                            if ui
                                                .button(if latest.is_some() {
                                                    "放弃并载入最新内容"
                                                } else {
                                                    "确认放弃草稿"
                                                })
                                                .clicked()
                                            {
                                                reload = true;
                                                ui.close();
                                            }
                                        });
                                        if ui
                                            .add_enabled(
                                                !self.busy
                                                    && !invalid_stage
                                                    && !editor.fields.title.trim().is_empty(),
                                                Button::new("另存为新任务").small(),
                                            )
                                            .clicked()
                                        {
                                            copy_from = editor.target().map(|t| t.0);
                                            change =
                                                Some(Change::CreateTask(editor.composed_fields()));
                                        }
                                    });
                                });
                        }
                        if !project.stages.is_empty() || editor.fields.stage.is_some() {
                            ui.horizontal(|ui| {
                                field_label(ui, "状态");
                                if !stale && latest.is_some_and(Task::completed) {
                                    ui.label(
                                        RichText::new(crate::store::DONE).color(palette().accent),
                                    );
                                } else {
                                    let label = editor
                                        .fields
                                        .stage
                                        .as_deref()
                                        .unwrap_or(crate::store::PENDING);
                                    egui::ComboBox::from_id_salt("task_stage")
                                        .width((ui.available_width() - 18.).max(80.))
                                        .truncate()
                                        .selected_text(label)
                                        .show_ui(ui, |ui| {
                                            editor.dirty |= ui
                                                .selectable_value(
                                                    &mut editor.fields.stage,
                                                    None,
                                                    crate::store::PENDING,
                                                )
                                                .changed();
                                            for name in &project.stages {
                                                editor.dirty |= ui
                                                    .selectable_value(
                                                        &mut editor.fields.stage,
                                                        Some(name.clone()),
                                                        name,
                                                    )
                                                    .changed();
                                            }
                                        });
                                }
                            });
                        }
                        enter_title = edit_task_fields(ui, editor, &self.today, &self.ime, input);
                    });
                ui.separator();
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.;
                    let before = editor.fields.project_id;
                    let project = self
                        .snapshot
                        .projects
                        .iter()
                        .find(|p| p.id == before)
                        .expect("task project must be in snapshot");
                    egui::ComboBox::from_id_salt("edit_project")
                        .width((ui.available_width() - 146.).max(85.))
                        .truncate()
                        .selected_text(project_label(project))
                        .show_ui(ui, |ui| {
                            for project in &self.snapshot.projects {
                                ui.selectable_value(
                                    &mut editor.fields.project_id,
                                    project.id,
                                    project_label(project),
                                );
                            }
                        });
                    if editor.fields.project_id != before {
                        editor.fields.stage = None;
                        editor.dirty = true;
                    }
                    let more = ui.button("···").on_hover_text("置顶、标签、删除");
                    egui::Popup::menu(&more).show(|ui| {
                        ui.set_width(210.);
                        editor.dirty |= ui.checkbox(&mut editor.fields.pinned, "置顶").changed();
                        field_label(ui, "标签");
                        editor.dirty |= ui
                            .add(
                                TextEdit::singleline(&mut editor.labels)
                                    .hint_text(RichText::new("多个标签用逗号隔开").weak())
                                    .desired_width(f32::INFINITY),
                            )
                            .changed();
                        if editor.dirty && ui.button("放弃修改").clicked() {
                            discard = true;
                            ui.close();
                        }
                        if let Some(original) = &editor.original
                            && !stale
                            && !self.busy
                        {
                            ui.separator();
                            drag::delete_menu_item(ui, original);
                        }
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let ready = !self.busy
                            && !invalid_stage
                            && !stale
                            && !editor.fields.title.trim().is_empty();
                        let label = if editor.original.is_none() {
                            "创建任务"
                        } else if editor.dirty {
                            "保存修改"
                        } else {
                            "已保存"
                        };
                        if ui
                            .add_enabled(
                                ready && (editor.original.is_none() || editor.dirty),
                                primary_button(label),
                            )
                            .on_hover_text(self.keymap.label(Shortcut::SaveTask))
                            .clicked()
                            || (ready && (save_shortcut || enter_title))
                        {
                            change = Some(editor.save());
                        }
                    });
                });
            });
        if reload {
            self.editor = latest.map(Draft::edit);
            self.error = None;
            ctx.request_repaint();
        } else if discard {
            self.editor = None;
        } else if close {
            self.close_editor();
        }
        if let Some(change) = change {
            if matches!(change, Change::CreateTask(_) | Change::EditTask(..)) {
                self.editor_save_from = Some(self.view);
                self.copy_from = copy_from;
            }
            self.submit(change);
        }
    }

    fn task_date_picker(&mut self, ctx: &Context) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        let Some((field, picker)) = &mut editor.date_picker else {
            return;
        };
        let today = Local::now().date_naive();
        let response = egui::Modal::new(egui::Id::new("task_date_picker"))
            .frame(card().inner_margin(16))
            .backdrop_color(Color32::from_black_alpha(50))
            .show(ctx, |ui| {
                ui.set_width(286.);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(match field {
                            DateField::Start => "开始日期",
                            DateField::Due => "截止日期",
                        })
                        .strong()
                        .size(16.),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if icon_button(ui, Icon::Close, "关闭 · Esc").clicked() {
                            ui.close();
                        }
                    });
                });
                let mut day = picker.show_month(ui, today, calendar::MonthContent::Picker);
                ui.separator();
                ui.horizontal(|ui| {
                    ui.spacing_mut().button_padding = vec2(7., 5.);
                    for (title, date) in selection::quick_dates(today) {
                        if ui.button(title).clicked() {
                            day = Some(date);
                        }
                    }
                });
                day
            });
        let chosen = response.inner;
        if let Some(day) = chosen {
            editor.dirty = true;
            match field {
                DateField::Start => editor.start = day.to_string(),
                DateField::Due => {
                    let previous = normalize_due(&editor.due).unwrap_or_default();
                    editor.due = format!("{day}{}", previous.get(10..).unwrap_or_default());
                }
            }
        }
        if response.should_close() || chosen.is_some() {
            editor.date_picker = None;
        }
    }

    fn task_buttons(&mut self, ui: &mut Ui) {
        let label = if self.new_draft.is_some()
            || self
                .editor
                .as_ref()
                .is_some_and(|d| d.original.is_none() && d.dirty)
        {
            "继续草稿"
        } else {
            "＋ 新建任务"
        };
        if ui
            .add_enabled(self.ready && !self.busy, primary_button(label))
            .on_hover_text(self.keymap.label(Shortcut::NewTask))
            .clicked()
        {
            self.new_task(ui.ctx());
        }
        if self.view.is_list() {
            let button = icon_button(ui, Icon::Sort, "排序与多选");
            egui::Popup::menu(&button).show(|ui| {
                if ui
                    .button("选择全部可见任务")
                    .on_hover_text("Ctrl+A · Ctrl 单击多选，Shift 连选")
                    .clicked()
                {
                    self.select_all_visible();
                    ui.close();
                }
                if self.view == View::Completed {
                    return;
                }
                ui.separator();
                for (sort, label) in [
                    (drag::Sort::Manual, "手动排序"),
                    (drag::Sort::Priority, "按优先级"),
                    (drag::Sort::Date, "按截止日期"),
                ] {
                    if ui.selectable_value(&mut self.sort, sort, label).clicked() {
                        self.refresh_rows();
                        ui.close();
                    }
                }
            });
        }
    }

    fn today_banner(&mut self, ui: &mut Ui, date: NaiveDate) {
        let w = ui.available_width();
        let h = (ui.available_height() * 0.215)
            .clamp(112., 262.)
            .min((w / 4.15).max(112.));
        let (r, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
        self.appearance.scene().paint(ui, r, 16, true);
        let p = ui.painter();
        let left = r.left() + if w > 600. { 26. } else { 19. };
        let y = r.center().y;
        let weekday = calendar::WEEKDAYS[date.weekday().num_days_from_monday() as usize];
        let stamp = format!("{}月{}日   星期{}", date.month(), date.day(), weekday);
        p.text(
            pos2(left, y - h * 0.265),
            Align2::LEFT_CENTER,
            stamp,
            FontId::proportional(13.5),
            Color32::WHITE,
        );
        p.text(
            pos2(left - 1., y - 2.),
            Align2::LEFT_CENTER,
            "今天",
            style::heading_font(if h < 135. { 26. } else { 32. }),
            Color32::WHITE,
        );
        let label = match (self.counts.today, self.counts.overdue) {
            _ if !self.ready => "正在读取任务".to_owned(),
            (0, _) => "今日待办已清空".to_owned(),
            (n, 0) => format!("还有 {n} 项待办"),
            (n, late) => format!("{n} 项待办   ·   {late} 项已逾期"),
        };
        p.text(
            pos2(left, y + h * 0.265),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(14.),
            Color32::WHITE,
        );
        let area = Rect::from_center_size(r.right_top() + vec2(-28., 28.), vec2(32., 32.));
        let button = ui
            .interact(area, ui.id().with("choose_art"), Sense::click())
            .on_hover_text("切换插画与外观");
        button.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "切换插画与外观")
        });
        p.rect_filled(
            area,
            10,
            Color32::from_black_alpha(if button.hovered() { 150 } else { 81 }),
        );
        paint_icon(p, Icon::Scenery, area.center(), Color32::WHITE);
        style::focus_ring(ui, &button, area, 10);
        if button.clicked() {
            self.appearance.start(ui.ctx());
        }
    }

    fn workspace(&mut self, ctx: &Context) {
        let mut action = None;
        egui::CentralPanel::default()
            .frame(page_frame())
            .show(ctx, |ui| {
                style::page_transition(ui, (self.view, self.board, self.calendar_view));
                let now = Local::now().naive_local();
                let date = now.date();
                let banner = self.view == View::Today
                    && self.appearance.scene() != art::Scene::Plain
                    && ui.available_height() >= 530.;
                if banner {
                    self.today_banner(ui, date);
                } else {
                    let title = self.view.title(&self.snapshot.projects).to_owned();
                    let caption = match self.view {
                        View::Today => date.format("%-m月%-d日").to_string(),
                        View::Project(id) => self
                            .snapshot
                            .projects
                            .iter()
                            .find(|p| p.id == id)
                            .map(|p| {
                                format!(
                                    "{} 项待办   ·   {} 项已完成",
                                    p.open_count,
                                    p.task_count - p.open_count
                                )
                            })
                            .expect("selected project"),
                        View::Open if self.search.starts_with('#') => self.search.clone(),
                        View::Open | View::Week | View::Completed | View::Matrix => {
                            format!("{} 项任务", self.visible_rows.len())
                        }
                        _ => String::new(),
                    };
                    page_heading(
                        ui,
                        &title,
                        (!caption.is_empty()).then_some(caption.as_str()),
                        |ui| self.task_buttons(ui),
                    );
                }
                ui.add_space(if banner { 10. } else { 12. });
                if let View::Project(id) = self.view
                    && self.ready
                {
                    self.stage_filters(ui, id);
                }
                let mut capture = None;
                if self.view.is_list() {
                    if !self.drop_bar(ui) {
                        if self.selection.active() {
                            self.selection_bar(ui);
                        } else if banner {
                            ui.horizontal_top(|ui| {
                                let w = ui.available_width();
                                ui.allocate_ui_with_layout(
                                    vec2((w - 156.).max(128.), 42.),
                                    Layout::top_down(Align::Min),
                                    |ui| capture = self.search_bar(ui, now),
                                );
                                ui.allocate_ui_with_layout(
                                    vec2(ui.available_width(), 42.),
                                    Layout::right_to_left(Align::Center),
                                    |ui| self.task_buttons(ui),
                                );
                            });
                        } else {
                            capture = self.search_bar(ui, now);
                        }
                    }
                    ui.add_space(10.);
                }
                if let Some(error) = &self.error {
                    Frame::new()
                        .fill(palette().danger_bg)
                        .corner_radius(7)
                        .inner_margin(Margin::symmetric(11, 7))
                        .show(ui, |ui| {
                            ui.label(RichText::new(error).color(palette().danger))
                        });
                    ui.add_space(8.0);
                }
                if !self.ready {
                    if self.error.is_none() {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("正在读取任务");
                        });
                    } else if ui.button("重新连接数据库").clicked() {
                        match worker::spawn(self.database.clone(), ctx.clone()) {
                            Ok((changes, events)) => {
                                self.changes = changes;
                                self.events = events;
                                self.error = None;
                            }
                            Err(error) => self.error = Some(error.to_string()),
                        }
                    }
                    return;
                }
                match self.view {
                    View::Calendar => action = self.calendar_workspace(ui, date),
                    View::Gantt => {
                        let edited = self.edited_task_id();
                        let editable = !self.busy
                            && !self.overlay_open()
                            && !self.keymap.is_open()
                            && self
                                .editor
                                .as_ref()
                                .is_none_or(|editor| editor.date_picker.is_none());
                        let project = self.gantt.selected_project();
                        let period = self.gantt.period_start();
                        action = style::sheet()
                            .inner_margin(Margin::same(12))
                            .show(ui, |ui| {
                                self.gantt.show(ui, &self.snapshot, date, edited, editable)
                            })
                            .inner;
                        if project != self.gantt.selected_project()
                            || period != self.gantt.period_start()
                            || self
                                .editor
                                .as_ref()
                                .and_then(|d| d.original.as_deref())
                                .is_some_and(|t| !self.gantt.shows_task(t))
                        {
                            self.close_editor();
                        }
                    }
                    View::Matrix => action = self.matrix(ui),
                    View::Project(id) if self.board => action = self.project_board(ui, id),
                    _ if self.visible_rows.is_empty() && self.departure.is_none() => {
                        self.empty_tasks(ui, capture.as_ref())
                    }
                    _ => action = self.grouped_list(ui),
                }
            });
        self.perform_action(ctx, action);
    }

    fn open_editor(&mut self, ctx: &Context, position: usize) {
        let id = self.snapshot.tasks[position].id;
        if self.edited_task_id() != Some(id) {
            if self.board {
                self.locate = Some(id);
            }
            self.close_editor();
            self.editor = Some(
                self.task_drafts
                    .remove(&id)
                    .unwrap_or_else(|| Draft::edit(&self.snapshot.tasks[position])),
            );
            ctx.request_repaint();
        }
    }

    fn reveal_task(&mut self, ctx: &Context, position: usize) {
        let task = &self.snapshot.tasks[position];
        self.locate = Some(task.id);
        self.select_view(if task.completed() {
            View::Completed
        } else {
            View::Open
        });
        self.search.clear();
        self.refresh_rows();
        self.open_editor(ctx, position);
        ctx.request_repaint();
    }

    fn perform_action(&mut self, ctx: &Context, action: Option<RowAction>) {
        match action {
            Some(RowAction::Open(position)) => {
                let modifiers = ctx.input(|i| i.modifiers);
                let id = self.snapshot.tasks[position].id;
                if self.view.is_list()
                    && (self.selection.active() || modifiers.command || modifiers.shift)
                {
                    self.select_rows(id, modifiers.shift);
                    return;
                }
                self.open_editor(ctx, position);
            }
            Some(RowAction::Toggle(position)) => {
                let task = &self.snapshot.tasks[position];
                if self.view.is_list()
                    && (self.selection.active()
                        || ctx.input(|i| i.modifiers.command || i.modifiers.shift))
                {
                    self.select_rows(task.id, ctx.input(|i| i.modifiers.shift));
                    return;
                }
                if self.has_unsaved(task.id) {
                    self.motion.notify("请先保存这项任务的草稿".into(), None);
                    return;
                }
                self.submit(Change::SetCompleted(
                    Box::new(task.clone()),
                    !task.completed(),
                ));
            }
            Some(RowAction::Reschedule(edit)) if self.has_unsaved(edit.task_id) => {
                self.motion
                    .notify("请先保存这项任务的草稿，再调整排期".into(), None);
            }
            Some(RowAction::Reschedule(edit)) => self.submit(Change::Reschedule(edit)),
            None => {}
        }
    }

    fn search_bar(&mut self, ui: &mut Ui, now: chrono::NaiveDateTime) -> Option<capture::Capture> {
        let active = !self.overlay_open()
            && !self.keymap.is_open()
            && self
                .editor
                .as_ref()
                .is_none_or(|editor| editor.date_picker.is_none());
        let focus = active
            && (std::mem::take(&mut self.focus_search)
                || self.keymap.consume(ui.ctx(), Shortcut::Search));
        let mut capture = None;
        let p = palette();
        let input_id = ui.make_persistent_id("tasks_search");
        let selected = ui.memory(|m| m.has_focus(input_id));
        let frame = Frame::new()
            .fill(p.surface)
            .stroke(Stroke::new(1., if selected { p.accent } else { p.border }))
            .corner_radius(11)
            .inner_margin(Margin::symmetric(12, 5));
        let changed = frame
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.set_min_height(30.);
                    let (icon, _) = ui.allocate_exact_size(vec2(18., 29.), Sense::hover());
                    let query = !self.search.is_empty();
                    paint_icon(
                        ui.painter(),
                        if self.search.starts_with('#') {
                            Icon::Tag
                        } else {
                            Icon::Search
                        },
                        icon.center(),
                        if selected { p.accent } else { p.muted },
                    );
                    let show_hint = ui.available_width() > 310.;
                    let width = ui.available_width()
                        - if query {
                            if show_hint { 108. } else { 38. }
                        } else if show_hint {
                            55.
                        } else {
                            0.
                        };
                    let response = ui.add_sized(
                        [width.max(30.), 29.],
                        TextEdit::singleline(&mut self.search)
                            .id(input_id)
                            .return_key(None)
                            .hint_text(RichText::new("搜索任务，回车添加").weak())
                            .frame(false),
                    );
                    if self.search.is_empty() {
                        self.parse_capture = true;
                    }
                    if !self.search.is_empty() {
                        capture = capture::Capture::parse(&self.search, now);
                    }
                    if focus {
                        response.request_focus();
                    }
                    let ready =
                        active && self.ready && !self.busy && !self.search.trim().is_empty();
                    let enter = response.has_focus()
                        && ui.input(|input| self.ime.plain_enter(&input.events));
                    let mut add = false;
                    if query {
                        if icon_button(ui, Icon::Close, "清除搜索").clicked() {
                            self.search.clear();
                            response.request_focus();
                            return true;
                        }
                        if show_hint {
                            add = ui
                                .add_enabled(
                                    ready,
                                    Button::new(RichText::new("添加").color(p.accent))
                                        .fill(p.selected)
                                        .stroke(Stroke::NONE)
                                        .min_size(vec2(54., 28.)),
                                )
                                .on_hover_text("按回车直接添加任务")
                                .clicked();
                        }
                    } else if show_hint {
                        let shortcut = self.keymap.label(Shortcut::Search);
                        if shortcut.len() <= 7 {
                            ui.label(RichText::new(shortcut).size(12.).color(p.muted));
                        }
                    }
                    if ready && (enter || add) && self.submit_capture(capture.as_ref()) {
                        response.request_focus();
                        return true;
                    }
                    response.changed()
                })
                .inner
            })
            .inner;
        if let Some(options) = &capture
            && !self.search.is_empty()
        {
            let previous = self.parse_capture;
            options.preview(ui, &mut self.parse_capture, now.date());
            if previous != self.parse_capture {
                self.focus_search = true;
                ui.ctx().request_repaint();
            }
        }
        if changed {
            self.departure = None;
            self.refresh_rows();
        }
        capture
    }

    fn capture_draft(&self, capture: Option<&capture::Capture>) -> Draft {
        let mut draft = self.task_defaults();
        if let Some(options) = capture.filter(|_| self.parse_capture) {
            options.apply(&mut draft);
        } else {
            draft.fields.title = self.search.trim().to_owned();
        }
        draft
    }

    fn submit_capture(&mut self, capture: Option<&capture::Capture>) -> bool {
        let draft = self.capture_draft(capture);
        self.submit(draft.save());
        if self.busy {
            self.quick_add = Some((self.view, std::mem::take(&mut self.search)));
        }
        self.busy
    }

    fn empty_tasks(&mut self, ui: &mut Ui, options: Option<&capture::Capture>) {
        if !self.search.trim().is_empty() {
            let mut draft = self.capture_draft(options);
            card().inner_margin(Margin::same(16)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (icon, _) = ui.allocate_exact_size(vec2(33., 33.), Sense::hover());
                    ui.painter().rect_filled(icon, 8, palette().selected);
                    paint_icon(ui.painter(), Icon::Plus, icon.center(), palette().accent);
                    let width = (ui.available_width() - 112.).max(45.);
                    let (area, resp) = ui.allocate_exact_size(vec2(width, 44.), Sense::hover());
                    text_line(
                        ui,
                        Rect::from_min_max(area.min, area.max - vec2(0., 20.)),
                        &draft.fields.title,
                        15.,
                        palette().ink,
                    );
                    resp.on_hover_text(&draft.fields.title);
                    let project = self
                        .snapshot
                        .projects
                        .iter()
                        .find(|p| p.id == draft.fields.project_id)
                        .expect("project of new task");
                    let mut caption = project_label(project).to_owned();
                    if let Some(name) = &draft.fields.stage {
                        caption.push_str(&format!(" · {name}"));
                    } else if !project.stages.is_empty() {
                        caption.push_str(" · 待完成");
                    }
                    if draft.due.is_empty() {
                        caption.push_str(" · 无日期");
                    } else if draft.due == self.today {
                        caption.push_str(" · 今天");
                    } else {
                        caption.push_str(&format!(
                            " · {}",
                            draft.due.get(..16).unwrap_or(&draft.due).replace('T', " ")
                        ));
                    }
                    text_line(
                        ui,
                        Rect::from_min_max(area.min + vec2(0., 24.), area.max),
                        &caption,
                        12.,
                        palette().muted,
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let can_edit = self.ready
                            && !self.busy
                            && self.new_draft.is_none()
                            && !self
                                .editor
                                .as_ref()
                                .is_some_and(|e| e.dirty && e.original.is_none());
                        if ui
                            .add_enabled(can_edit, Button::new("编辑后添加"))
                            .on_hover_text("先补充备注、状态或排期，再保存任务")
                            .on_disabled_hover_text("请先完成未保存的草稿")
                            .clicked()
                        {
                            self.close_editor();
                            draft.dirty = true;
                            self.search.clear();
                            self.refresh_rows();
                            self.editor = Some(draft);
                            ui.ctx().request_repaint();
                        }
                    });
                });
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    field_label(ui, "当前列表没有匹配项");
                    if ui.link("全局搜索").clicked() {
                        self.start_find();
                        self.finder.search_for(self.search.trim());
                        ui.ctx().request_repaint();
                    }
                    if ui.link("清除").clicked() {
                        self.search.clear();
                        self.refresh_rows();
                        self.focus_search = true;
                    }
                });
            });
            return;
        }
        card().inner_margin(Margin::same(20)).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.vertical_centered(|ui| {
                if ui.available_height() > 180. {
                    art::paper(ui, false);
                    ui.add_space(7.);
                }
                ui.label(
                    RichText::new(match self.view {
                        View::Today => "今天的待办都处理好了",
                        View::Project(_)
                            if self.stage_filter.as_deref() == Some(crate::store::DONE) =>
                        {
                            "还没有已完成的任务"
                        }
                        View::Project(_) if self.stage_filter.is_some() => "这个状态下暂无任务",
                        View::Completed => "还没有已完成的任务",
                        _ => "暂无任务",
                    })
                    .font(style::heading_font(17.)),
                );
                if self.stage_filter.as_deref() == Some(crate::store::DONE) {
                    field_label(ui, "新任务会加入「待完成」");
                } else if self.view != View::Completed {
                    field_label(ui, "输入任务名后按回车，例如“明天下午三点开会 #工作 !1”");
                }
                ui.add_space(22.);
            });
        });
    }

    fn calendar_workspace(&mut self, ui: &mut Ui, today: NaiveDate) -> Option<RowAction> {
        let mut mode = self.calendar_view;
        if !self.overlay_open()
            && !self.keymap.is_open()
            && !egui::Popup::is_any_open(ui.ctx())
            && !drag::dragging(ui.ctx())
            && self
                .editor
                .as_ref()
                .is_none_or(|draft| draft.date_picker.is_none())
            && ui.rect_contains_pointer(ui.max_rect())
        {
            let scroll = ui.input(|i| {
                if i.modifiers == egui::Modifiers::SHIFT {
                    i.raw_scroll_delta.x + i.raw_scroll_delta.y
                } else {
                    0.
                }
            });
            if scroll != 0. {
                let id = ui.id().with("calendar_wheel");
                let now = ui.input(|i| i.time);
                let old = ui.data(|d| d.get_temp::<f64>(id));
                if old.is_none_or(|at| now - at > 0.17) {
                    self.close_editor();
                    self.calendar.navigate(mode, scroll < 0.);
                    ui.data_mut(|d| d.insert_temp(id, now));
                }
            }
        }
        ui.horizontal(|ui| {
            ui.selectable_value(&mut mode, CalendarView::Month, "月视图")
                .on_hover_text(format!(
                    "{} · 双击日期新建，Shift + 滚轮翻月",
                    self.keymap.label(Shortcut::Month)
                ));
            ui.selectable_value(&mut mode, CalendarView::Week, "周视图")
                .on_hover_text(format!(
                    "{} · 双击日期看当天，Shift + 滚轮翻周",
                    self.keymap.label(Shortcut::Week)
                ));
            ui.selectable_value(&mut mode, CalendarView::Day, "日视图")
                .on_hover_text(format!(
                    "{} · 拖到日期改期，Shift + 滚轮翻天",
                    self.keymap.label(Shortcut::Day)
                ));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_sized(
                        [116., 34.],
                        style::toggle("只看待办", &mut self.calendar.hide_done),
                    )
                    .changed()
                    && self.calendar.hide_done
                    && self.edited_task_id().is_some_and(|id| {
                        self.snapshot
                            .tasks
                            .iter()
                            .any(|t| t.id == id && t.completed())
                    })
                {
                    self.close_editor();
                }
            });
        });
        self.select_calendar(mode);
        ui.add_space(8.0);
        let previous = self.calendar.selected();
        if self.calendar_view == CalendarView::Week {
            let edited_task = self.edited_task_id();
            let action = style::sheet()
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    self.calendar.show_week(
                        ui,
                        today,
                        WeekAgenda {
                            index: &self.calendar_tasks,
                            tasks: &self.snapshot.tasks,
                            edited_task,
                            editable: !self.busy,
                        },
                    )
                })
                .inner;
            if previous != self.calendar.selected() {
                self.close_editor();
            }
            return match action {
                Some(CalendarAction::Task(action)) => Some(action),
                Some(CalendarAction::Day) => {
                    self.select_calendar(CalendarView::Day);
                    None
                }
                Some(CalendarAction::NewTask) => {
                    self.new_task(ui.ctx());
                    None
                }
                None => None,
            };
        }
        let event = style::sheet()
            .inner_margin(Margin::same(11))
            .show(ui, |ui| {
                if mode == CalendarView::Day {
                    self.calendar
                        .show_day(ui, today, &self.calendar_tasks, &self.snapshot.tasks)
                        .then_some(CalendarAction::NewTask)
                } else {
                    self.calendar.show_month(
                        ui,
                        today,
                        calendar::MonthContent::Schedule(
                            &self.calendar_tasks,
                            &self.snapshot.tasks,
                        ),
                    );
                    self.calendar.take_action()
                }
            })
            .inner;
        if previous != self.calendar.selected() {
            self.close_editor();
        }
        ui.add_space(13.0);
        if let Some(event) = event
            && !self.busy
        {
            match event {
                CalendarAction::Task(action) => return Some(action),
                CalendarAction::Day => {
                    self.select_calendar(CalendarView::Day);
                    ui.ctx().request_repaint();
                    return None;
                }
                CalendarAction::NewTask => self.new_task(ui.ctx()),
            }
        }
        let day = self.calendar.selected();
        let rows = self
            .calendar_tasks
            .visible(day, &self.snapshot.tasks, self.calendar.hide_done);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!(
                    "{}月{}日 · 周{}",
                    day.month(),
                    day.day(),
                    ["一", "二", "三", "四", "五", "六", "日"]
                        [day.weekday().num_days_from_monday() as usize]
                ))
                .font(style::heading_font(17.)),
            );
            if !rows.is_empty() {
                ui.label(RichText::new(format!("{} 项任务", rows.len())).color(palette().muted));
            }
        });
        if rows.is_empty() {
            ui.label(
                RichText::new(if self.calendar.hide_done {
                    "当天没有未完成的任务"
                } else {
                    "当天没有到期任务"
                })
                .color(palette().muted),
            );
            return None;
        }
        style::sheet()
            .show(ui, |ui| {
                self.task_list(ui, rows, egui::Id::new(("calendar_rows", day)))
            })
            .inner
    }

    fn edited_task_id(&self) -> Option<i64> {
        self.editor
            .as_ref()
            .and_then(|editor| editor.target())
            .map(|target| target.0)
    }

    fn task_list(&self, ui: &mut Ui, rows: &[usize], scroll_id: egui::Id) -> Option<RowAction> {
        let mut action = None;
        egui::ScrollArea::vertical()
            .id_salt(scroll_id)
            .auto_shrink([false, true])
            .show_rows(ui, task_row_height(), rows.len(), |ui, range| {
                drag::scroll(ui);
                for &position in &rows[range] {
                    if let Some(row_action) = self.list_row(ui, position, [None; 2]) {
                        action = Some(row_action);
                    }
                }
            });
        action
    }

    fn list_row(
        &self,
        ui: &mut Ui,
        position: usize,
        neighbors: [Option<i64>; 2],
    ) -> Option<RowAction> {
        let task = &self.snapshot.tasks[position];
        task_row(
            ui,
            task,
            self.task_project(task),
            &self.today,
            position,
            TaskRowState {
                neighbors,
                selected: self.edited_task_id() == Some(task.id)
                    || self.selection.contains(task.id),
                selecting: self.selection.active(),
                busy: self.busy,
                details: RowDetails {
                    draft: self.task_drafts.contains_key(&task.id),
                    project_view: matches!(self.view, View::Project(_)),
                },
                sortable: self.view.is_list(),
            },
        )
    }

    fn task_project(&self, task: &Task) -> &Project {
        self.snapshot
            .projects
            .iter()
            .find(|p| p.id == task.fields.project_id)
            .expect("task project")
    }

    fn project_dialog(&mut self, ctx: &Context) {
        let Some(draft) = &mut self.project_editor else {
            return;
        };
        let mut close = false;
        let mut change = None;
        egui::Modal::new(egui::Id::new("project_editor"))
            .backdrop_color(Color32::from_black_alpha(55))
            .frame(card().inner_margin(Margin::same(19)))
            .show(ctx, |ui| {
                ui.set_width(330.);
                close = style::dialog_title(
                    ui,
                    Icon::Tasks,
                    if draft.id.is_some() {
                        "重命名项目"
                    } else {
                        "新建项目"
                    },
                );
                ui.add_space(7.0);
                let response = ui.add_enabled(
                    !self.busy,
                    TextEdit::singleline(&mut draft.name)
                        .return_key(None)
                        .hint_text(RichText::new("项目名称").weak())
                        .margin(Margin::symmetric(10, 7))
                        .desired_width(f32::INFINITY)
                        .char_limit(100),
                );
                if draft.focus {
                    response.request_focus();
                    draft.focus = false;
                }
                let enter =
                    response.has_focus() && ui.input(|input| self.ime.plain_enter(&input.events));
                ui.add_space(8.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let ready = !self.busy && !draft.name.trim().is_empty();
                    if ui.add_enabled(ready, primary_button("保存")).clicked() || (enter && ready)
                    {
                        change = Some(match draft.id {
                            Some(id) => Change::RenameProject(id, draft.name.clone()),
                            None => Change::CreateProject(draft.name.clone()),
                        });
                    }
                    close |= ui
                        .add_enabled(!self.busy, Button::new("取消").frame(false))
                        .clicked();
                });
            });
        if close && !self.busy {
            self.project_editor = None;
        }
        if let Some(change) = change {
            self.submit(change);
        }
    }

    fn backup_dialog(&mut self, ctx: &Context) {
        if !self.backup_open {
            return;
        }
        let response = egui::Modal::new(egui::Id::new("data_backup"))
            .frame(card().inner_margin(Margin::same(22)))
            .backdrop_color(Color32::from_black_alpha(75))
            .show(ctx, |ui| {
                ui.set_width(428.);
                if style::dialog_title(ui, Icon::Backup, "数据备份") {
                    self.backup_open = false;
                }
                ui.add_space(10.);
                ui.label(style::heading("项目、状态、任务和备忘录", 15.));
                ui.label(
                    RichText::new("导入 JSON 会合并记录，跳过完全相同的内容。建议先导出当前数据。")
                        .size(13.5)
                        .color(palette().muted),
                );
                ui.add_space(6.);
                Frame::new()
                    .fill(palette().amber_bg)
                    .corner_radius(9)
                    .inner_margin(12)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new("备份包含任务备注和备忘录的完整原文，请妥善保管。")
                                .size(13.)
                                .color(palette().amber),
                        );
                    });
                ui.add_space(12.);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let enabled = self.ready && !self.busy;
                    let export = ui
                        .add_enabled(enabled, primary_button("导出备份…"))
                        .clicked();
                    let import = ui
                        .add_enabled(enabled, Button::new("导入备份…").min_size(vec2(95., 38.)))
                        .clicked();
                    let picker = || rfd::FileDialog::new().add_filter("爽记备份", &["json"]);
                    let change = if import {
                        picker().pick_file().map(Change::ImportBackup)
                    } else if export {
                        picker()
                            .set_file_name("plan-backup.json")
                            .save_file()
                            .map(Change::ExportBackup)
                    } else {
                        None
                    };
                    if let Some(change) = change {
                        self.backup_status = None;
                        self.submit(change);
                        self.backup_in_progress = self.busy;
                    }
                });
                if self.backup_in_progress {
                    ui.spinner();
                }
                if let Some(status) = &self.backup_status {
                    match status {
                        Ok(message) => ui.label(message),
                        Err(message) => ui.colored_label(palette().danger, message),
                    };
                }
            });
        if response.should_close() {
            self.backup_open = false;
        }
    }

    fn handle_exit(&mut self, ctx: &Context) {
        if self.exit == ExitState::Confirmed {
            return;
        }
        let requested = ctx.input(|i| i.viewport().close_requested());
        if !requested && self.exit != ExitState::Asking {
            return;
        }
        if requested && self.busy {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.motion
                .notify("正在保存，完成后请再关闭窗口".into(), None);
            return;
        }
        let drafts = self.task_drafts.len()
            + usize::from(self.new_draft.is_some())
            + usize::from(self.editor.as_ref().is_some_and(|d| d.dirty));
        if drafts == 0 {
            self.exit = ExitState::Idle;
            return;
        }
        if requested {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.exit = ExitState::Asking;
        }
        let mut review = false;
        let mut discard = false;
        let prompt = egui::Modal::new(egui::Id::new("exit_plan"))
            .frame(card().inner_margin(Margin::same(20)))
            .backdrop_color(Color32::from_black_alpha(64))
            .show(ctx, |ui| {
                ui.set_width(340.);
                ui.heading("要退出爽记吗？");
                ui.add_space(6.);
                if drafts > 0 {
                    ui.label(format!("还有 {drafts} 份任务草稿未保存，退出后将丢失。"));
                }

                ui.add_space(12.);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    review = ui.add(primary_button("查看草稿")).clicked();
                    discard = ui
                        .button(RichText::new("放弃并退出").color(palette().danger))
                        .clicked();
                    if ui.button("取消").clicked() {
                        ui.close();
                    }
                });
            });
        if discard {
            self.exit = ExitState::Confirmed;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if review || prompt.should_close() {
            self.exit = ExitState::Idle;
        }
        if review {
            if !self.editor.as_ref().is_some_and(|d| d.dirty) {
                self.close_editor();
                if self.new_draft.is_some() {
                    self.select_view(View::Open);
                    self.new_task(ctx);
                } else {
                    let id = *self.task_drafts.keys().min().unwrap();
                    if let Some(i) = self.snapshot.tasks.iter().position(|t| t.id == id) {
                        self.reveal_task(ctx, i);
                    } else {
                        self.select_view(View::Open);
                        self.editor = self.task_drafts.remove(&id);
                    }
                }
            }
            ctx.request_repaint();
        }
    }

    fn confirm_task_delete(&mut self, ctx: &Context) {
        let Some(task) = self.delete_target.as_deref() else {
            return;
        };
        let current = self.snapshot.tasks.iter().find(|item| item.id == task.id);
        let dirty = self.has_unsaved(task.id);
        let mut cancel = false;
        let mut confirm = false;
        let dialog = egui::Modal::new("delete_task".into())
            .frame(card().inner_margin(Margin::same(22)))
            .backdrop_color(Color32::from_black_alpha(80))
            .show(ctx, |ui| {
                ui.set_width(360.);
                ui.horizontal(|ui| {
                    ui.label(style::heading("删除任务？", 20.));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        cancel = icon_button(ui, Icon::Close, "取消 · Esc").clicked();
                    });
                });
                ui.add_space(6.);
                let p = palette();
                Frame::new()
                    .fill(p.soft)
                    .inner_margin(Margin::same(12))
                    .corner_radius(10)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(
                            egui::Label::new(style::heading(&task.fields.title, 16.)).truncate(),
                        )
                        .on_hover_text(&task.fields.title);
                        if let Some(project) = self
                            .snapshot
                            .projects
                            .iter()
                            .find(|pr| pr.id == task.fields.project_id)
                        {
                            let due = task
                                .fields
                                .due
                                .as_deref()
                                .map(editable_due)
                                .unwrap_or_else(|| "无截止日期".into());
                            field_label(ui, &format!("{}  ·  {due}", project_label(project)));
                        }
                    });
                ui.add_space(4.);
                let warning = match current {
                    None => "这条任务已在其他地方删除。",
                    Some(t) if t != task => "任务已被修改，请取消后重新核对。",
                    _ if dirty => "此任务有未保存的修改，请先保存或放弃修改。",
                    _ => "任务及其备注将永久删除，此操作无法撤销。",
                };
                ui.colored_label(p.danger, warning);
                ui.add_space(12.);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let remove = Button::new(RichText::new("确认删除").color(p.danger))
                        .fill(p.danger_bg)
                        .stroke(Stroke::NONE)
                        .corner_radius(9)
                        .min_size(vec2(94., 36.));
                    confirm = ui
                        .add_enabled(
                            current == Some(task) && !dirty && self.ready && !self.busy,
                            remove,
                        )
                        .clicked();
                    cancel |= ui
                        .add(Button::new("取消").min_size(vec2(78., 36.)))
                        .clicked();
                });
            });
        if cancel || dialog.should_close() {
            self.delete_target = None;
        } else if confirm {
            let task = self.delete_target.take().unwrap();
            self.submit(Change::DeleteTask(task));
        }
    }

    fn overlay_open(&self) -> bool {
        self.delete_target.is_some()
            || self.project_editor.is_some()
            || self.stage_editor.is_some()
            || self.appearance.open
            || self.about_open
            || self.backup_open
            || self.finder.open
            || self.weixin.open
            || self.connections.open
            || self.notifications.open
            || self.activity.editing()
            || self.exit != ExitState::Idle
    }

    fn handle_shortcuts(&mut self, ctx: &Context) {
        if self.overlay_open() {
            if self.project_editor.is_some()
                && !self.busy
                && !self.ime.composing_this_frame()
                && ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::Escape))
            {
                self.project_editor = None;
            }
            return;
        }
        self.keymap.settings_input(ctx);
        if !self.keymap.is_open()
            && !self.ime.composing_this_frame()
            && !self.gantt.is_dragging()
            && ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::Escape))
        {
            if egui::Popup::is_any_open(ctx) {
                egui::Popup::close_all(ctx);
                return;
            }
            if self.view == View::Memos {
                self.memos.escape();
                return;
            }
            if self.selection.active() {
                self.selection.clear();
                return;
            } else if let Some(editor) = &mut self.editor {
                if editor.date_picker.is_some() {
                    editor.date_picker = None;
                } else {
                    self.close_editor();
                }
            } else if self.view.is_list() && !self.search.is_empty() {
                self.search.clear();
                self.refresh_rows();
            }
            return;
        }
        if self.keymap.is_open()
            || self
                .editor
                .as_ref()
                .is_some_and(|d| d.date_picker.is_some())
        {
            return;
        }
        if self.keymap.consume(ctx, Shortcut::Sidebar) {
            self.toggle_navigation(ctx);
            return;
        }
        if matches!(self.view, View::Project(_)) && self.keymap.consume(ctx, Shortcut::Board) {
            self.toggle_board(ctx);
            return;
        }
        if self.keymap.consume(ctx, Shortcut::Find) {
            self.start_find();
            return;
        }
        if self.selection.active() && self.keymap.consume(ctx, Shortcut::Search) {
            self.selection.clear();
            self.focus_search = true;
        }
        if self.view.is_list() {
            self.list_keys(ctx);
        }
        if self.keymap.consume(ctx, Shortcut::Month) {
            self.select_calendar(CalendarView::Month);
        }
        if self.keymap.consume(ctx, Shortcut::Week) {
            self.select_calendar(CalendarView::Week);
        }
        if self.keymap.consume(ctx, Shortcut::Day) {
            self.select_calendar(CalendarView::Day);
        }
        if self.keymap.consume(ctx, Shortcut::Gantt) {
            self.select_view(View::Gantt);
        }
        if matches!(self.view, View::Calendar | View::Gantt) {
            for (action, forward) in [(Shortcut::Previous, false), (Shortcut::Next, true)] {
                if self.keymap.consume(ctx, action) {
                    self.close_editor();
                    if self.view == View::Calendar {
                        self.calendar.navigate(self.calendar_view, forward);
                    } else {
                        self.gantt.navigate(forward);
                    }
                }
            }
            if self.keymap.consume(ctx, Shortcut::Today) {
                self.close_editor();
                let today = Local::now().date_naive();
                if self.view == View::Calendar {
                    self.calendar.select(today);
                } else {
                    self.gantt.focus(today);
                }
            }
        }
        if !matches!(
            self.view,
            View::Memos | View::Summary | View::Habits | View::Focus
        ) && self.ready
            && !self.busy
            && self.keymap.consume(ctx, Shortcut::NewTask)
        {
            self.new_task(ctx);
        }
    }
}

impl eframe::App for PlanApp {
    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        match crate::reminders::runtime::retry_busy(|| {
            crate::activity::open(&self.database)
                .and_then(|db| crate::reminders::Settings::load(&db))
        }) {
            Ok(settings) if settings.background => {
                let link = self.weixin.detach(&settings);
                if self.on_close.send(link).is_err() {
                    eprintln!("无法转入后台提醒");
                }
            }
            Ok(_) => {}
            Err(e) => eprintln!("无法确认后台提醒权限，已停止 · {e:#}"),
        }
    }
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        if self.last_settings_poll.elapsed() >= std::time::Duration::from_secs(3) {
            self.last_settings_poll = std::time::Instant::now();
            self.appearance.sync_external(ctx);
            self.keymap.sync_external();
        }
        ctx.request_repaint_after(std::time::Duration::from_secs(3));
        self.appearance.begin_frame(ctx);
        self.appearance.draw_wallpaper(ctx);
        self.weixin.poll(ctx, &self.database);
        self.connections.poll(ctx);
        if self.departure.as_ref().is_some_and(|row| row.finished(ctx)) {
            self.departure = None;
        }
        self.ime.update(ctx);
        self.poll(ctx);
        self.memos.poll(ctx, self.finder.open);
        let day = today();
        if day != self.today {
            egui::Popup::close_id(ctx, egui::Id::new("postpone_tasks"));
            let new_day = Local::now().date_naive();
            let was_today = self.calendar.selected().to_string() == self.today;
            if was_today && self.editor.is_none() && !drag::dragging(ctx) {
                self.calendar.select(new_day);
            }
            self.today = day;
            self.preview_day = false;
            self.overview.select(new_day);
            self.refresh_rows();
        }
        ctx.request_repaint_after(std::time::Duration::from_secs(60));
        self.activity.tick(ctx);
        self.poll_notifications(ctx);
        if self.exit == ExitState::Idle && !drag::dragging(ctx) {
            self.handle_shortcuts(ctx);
        }
        self.sidebar(ctx);
        let finish_title_bar = window::title_bar(ctx);
        if self.view != View::Gantt || !self.ready {
            self.gantt.cancel_drag();
        }
        if matches!(
            self.view,
            View::Memos | View::Focus | View::Habits | View::Summary
        ) {
            self.drawer.clear();
        }
        if self.view == View::Memos {
            self.memos
                .show(ctx, &self.keymap, &self.ime, self.overlay_open());
        } else if matches!(self.view, View::Focus | View::Habits) {
            self.activity.show(
                ctx,
                self.view,
                &self.database,
                &self.snapshot,
                &self.ime,
                self.appearance.scene(),
            );
        } else if self.view == View::Summary {
            if let Some(position) = self.summary.show(ctx, &self.snapshot) {
                self.reveal_task(ctx, position);
            }
        } else {
            self.right_panel(ctx);
            self.workspace(ctx);
            self.task_date_picker(ctx);
        }
        finish_title_bar();
        self.confirm_task_delete(ctx);
        self.project_dialog(ctx);
        self.stage_dialog(ctx);
        self.memos.tick(ctx);
        self.keymap.show(ctx, &mut self.settings_drawer);
        self.about_dialog(ctx);
        self.backup_dialog(ctx);
        self.appearance.dialog(ctx, &mut self.settings_drawer);
        if !self.overlay_open() && !self.keymap.is_open() && !drag::dragging(ctx) {
            self.notifications.show_banner(ctx);
        }
        self.notification_dialog(ctx);
        self.find_dialog(ctx);
        let background = self.connections.background_wechat();
        if self.connections.dialog(
            ctx,
            self.weixin.status(background),
            &mut self.settings_drawer,
        ) {
            self.weixin.open = true;
        }
        self.weixin.dialog(ctx, &self.database, background);
        self.settings_drawer.finish(ctx, self.overlay_open());
        if std::mem::take(&mut self.weixin.show_notifications) {
            self.notifications.settings();
            ctx.request_repaint();
        }
        if self.exit == ExitState::Idle {
            self.drag_interactions(ctx);
        }
        if self.memos.handle_close(ctx) {
            self.select_view(View::Memos);
            ctx.request_repaint();
        } else {
            self.handle_exit(ctx);
        }
    }
}

fn today() -> String {
    Local::now().date_naive().to_string()
}

fn priority_name(priority: u8) -> &'static str {
    match priority {
        1 => "高",
        2 => "中",
        3 => "低",
        _ => "无",
    }
}

fn field_label(ui: &mut Ui, text: &str) {
    ui.label(
        RichText::new(text)
            .size(12.0)
            .strong()
            .color(palette().muted),
    );
}

fn project_label(project: &Project) -> &str {
    if project.id == INBOX_ID {
        "未分配项目"
    } else {
        &project.name
    }
}

fn edit_task_fields(
    ui: &mut Ui,
    editor: &mut Draft,
    today: &str,
    ime: &ImeInput,
    input: rich::live::Options<'_>,
) -> bool {
    let mut dates = egui::collapsing_header::CollapsingState::load_with_default_open(
        ui.ctx(),
        ui.make_persistent_id(("schedule", editor.target())),
        false,
    );
    dates.set_open(editor.show_dates);
    dates.show_body_unindented(ui, |ui| {
        Frame::new()
            .fill(palette().nav)
            .inner_margin(Margin::same(9))
            .corner_radius(8)
            .show(ui, |ui| {
                editor_date(ui, editor, DateField::Start);
                editor_date(ui, editor, DateField::Due);
                notifications::task_reminder(ui, editor);
                ui.horizontal(|ui| {
                    for (title, day) in [
                        ("今天", today.to_owned()),
                        (
                            "明天",
                            Local::now().date_naive().succ_opt().unwrap().to_string(),
                        ),
                    ] {
                        if ui.small_button(title).clicked() {
                            let due = format!("{day}{}", editor.due.get(10..).unwrap_or_default());
                            editor.dirty |= editor.due != due;
                            editor.due = due;
                        }
                    }
                    if ui.small_button("收起").clicked() {
                        editor.show_dates = false;
                    }
                });
            });
    });
    ui.add_space(5.);
    let target = editor.target();
    let id = target.map(|target| target.0);
    let title = style::title_input(
        ui,
        ("task_title", target),
        &mut editor.fields.title,
        21.,
        "要做什么？",
        1024,
    );
    if editor.focus_title {
        title.request_focus();
        editor.focus_title = false;
    }
    editor.dirty |= title.changed();
    let enter_title = title.has_focus() && ui.input(|i| ime.plain_enter(&i.events));
    let mut meta = Vec::new();
    if editor.fields.reminder_minutes.is_some() && !editor.due.is_empty() {
        meta.push(notifications::reminder_name(editor.fields.reminder_minutes));
    }
    if !editor.start.is_empty() {
        meta.push(format!("{} 开始", editor.start));
    }
    meta.extend(
        editor
            .labels
            .split([',', '，'])
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(|t| format!("#{t}")),
    );
    if !meta.is_empty() {
        let text = meta.join("   ·   ");
        ui.add(egui::Label::new(RichText::new(&text).size(13.).color(palette().muted)).truncate())
            .on_hover_text(text);
    }
    ui.add_space(6.);
    ui.horizontal(|ui| {
        ui.label(style::heading("备注", 14.));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui
                .small_button(if editor.preview { "编辑" } else { "预览" })
                .clicked()
            {
                editor.preview = !editor.preview;
                if !editor.preview {
                    editor.live.focus();
                }
            }
        });
    });
    let notes_id = egui::Id::new(("task_notes", target));
    if !editor.preview {
        editor.dirty |= editor
            .live
            .edit(ui, notes_id, &mut editor.fields.notes, 0., input);
    } else {
        egui::ScrollArea::vertical()
            .id_salt(("task_body_scroll", id))
            .min_scrolled_height(40.)
            .auto_shrink([false, false])
            .max_height(ui.available_height().max(40.))
            .show(ui, |ui| {
                if editor.fields.notes.is_empty() {
                    if ui.link("添加备注").clicked() {
                        editor.preview = false;
                        editor.live.focus();
                    }
                } else {
                    editor.dirty |= rich::show(ui, &mut editor.fields.notes);
                }
            });
    }
    enter_title
}

fn editor_date(ui: &mut Ui, editor: &mut Draft, field: DateField) {
    let (label, value, limit) = match field {
        DateField::Start => ("开始日期", &mut editor.start, 10),
        DateField::Due => ("截止日期", &mut editor.due, 40),
    };
    field_label(ui, label);
    let picked = ui
        .horizontal(|ui| {
            let width = (ui.available_width() - 76.).max(65.);
            editor.dirty |= ui
                .add_sized(
                    [width, 28.0],
                    TextEdit::singleline(value)
                        .id_salt(label)
                        .hint_text(
                            RichText::new(match field {
                                DateField::Start => "YYYY-MM-DD",
                                DateField::Due => "YYYY-MM-DD HH:MM",
                            })
                            .weak(),
                        )
                        .char_limit(limit),
                )
                .changed();
            let picked = icon_button(ui, Icon::Calendar, "选择日期").clicked();
            if ui
                .add_enabled_ui(!value.is_empty(), |ui| {
                    icon_button(ui, Icon::Close, "清除日期")
                })
                .inner
                .clicked()
            {
                value.clear();
                editor.dirty = true;
            }
            picked.then(|| parse_day(value))
        })
        .inner;
    if let Some(day) = picked {
        let date = day
            .or_else(|| parse_day(&editor.due))
            .unwrap_or_else(|| Local::now().date_naive());
        editor.date_picker = Some((field, Calendar::new(date)));
    }
}

fn configure_style(ctx: &Context) {
    let mut visuals = if ctx.theme() == egui::Theme::Dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    visuals.override_text_color = Some(palette().ink);
    visuals.weak_text_color = Some(palette().muted);
    visuals.widgets.noninteractive.fg_stroke.color = palette().ink;
    visuals.panel_fill = palette().canvas;
    visuals.window_fill = palette().surface;
    visuals.window_stroke = Stroke::new(1.0, palette().border);
    visuals.window_corner_radius = 15.into();
    visuals.window_shadow = egui::Shadow {
        offset: [0, 12],
        blur: 34,
        spread: 0,
        color: Color32::from_black_alpha(38),
    };
    visuals.popup_shadow = egui::Shadow {
        offset: [0, 5],
        blur: 18,
        spread: 0,
        color: Color32::from_black_alpha(36),
    };
    visuals.interact_cursor = Some(egui::CursorIcon::PointingHand);
    visuals.code_bg_color = palette().code;
    visuals.extreme_bg_color = palette().surface;
    visuals.faint_bg_color = palette().side;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, palette().border);
    visuals.widgets.inactive.bg_fill = palette().side;
    visuals.widgets.inactive.weak_bg_fill = palette().side;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, palette().border);
    visuals.widgets.hovered.bg_fill = palette().selected;
    visuals.widgets.hovered.weak_bg_fill = palette().selected;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, palette().accent.gamma_multiply(0.48));
    visuals.widgets.active.bg_fill = palette().selected;
    visuals.widgets.active.weak_bg_fill = palette().selected;
    for widget in [
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
    ] {
        widget.corner_radius = 8.into();
        widget.expansion = 0.;
    }
    visuals.selection.bg_fill = palette().selected;
    visuals.selection.stroke = Stroke::new(1.0, palette().accent);
    visuals.hyperlink_color = palette().accent;
    ctx.set_visuals(visuals);
    ctx.style_mut(|style| {
        style.spacing.item_spacing = vec2(8.0, 7.0);
        style.spacing.button_padding = vec2(11.0, 7.0);
        style
            .text_styles
            .insert(egui::TextStyle::Body, FontId::proportional(14.));
        style
            .text_styles
            .insert(egui::TextStyle::Button, FontId::proportional(13.5));
        style
            .text_styles
            .insert(egui::TextStyle::Heading, style::heading_font(21.));
        style.spacing.menu_margin = Margin::same(7);
        style.animation_time = 0.16;
        style.interaction.tooltip_delay = 0.55;
        style.spacing.scroll.dormant_handle_opacity = 0.16;
        style.scroll_animation = egui::style::ScrollAnimation::default();
        style.spacing.scroll.bar_width = 7.;
        style.spacing.scroll.floating_width = 3.;
        style.spacing.scroll.active_handle_opacity = 0.38;
        style.spacing.scroll.interact_handle_opacity = 0.66;
    });
}

fn configure_fonts(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    if let Some((bytes, index)) = cjk_font() {
        let mut cjk = FontData::from_static(bytes);
        cjk.index = index;
        fonts.font_data.insert("cjk".to_owned(), cjk.into());
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .push("cjk".into());
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .push("cjk".into());
    }
    fonts.font_data.insert(
        "heading".to_owned(),
        FontData::from_static(include_bytes!("../assets/heading.otf")).into(),
    );
    let mut heading = fonts.families[&FontFamily::Proportional].clone();
    heading.insert(0, "heading".to_owned());
    fonts
        .families
        .insert(style::heading_font(16.).family, heading);
    fonts.families.insert(
        rich::strong_family(),
        fonts.families[&FontFamily::Proportional].clone(),
    );
    ctx.set_fonts(fonts);
}

fn cjk_font() -> Option<(&'static [u8], u32)> {
    // Borrow one process-wide font buffer so the rasterizer can use a FontRef.
    static FONT: OnceLock<Option<(Vec<u8>, u32)>> = OnceLock::new();
    FONT.get_or_init(load_cjk_font)
        .as_ref()
        .map(|(bytes, index)| (bytes.as_slice(), *index))
}

#[cfg(target_os = "windows")]
fn load_cjk_font() -> Option<(Vec<u8>, u32)> {
    let bundled = std::env::current_exe().ok().and_then(|exe| {
        exe.parent()
            .map(|dir| dir.join("fonts/NotoSansCJKsc-Regular.otf"))
    });
    let system = std::env::var_os("WINDIR").map(|root| PathBuf::from(root).join("Fonts/msyh.ttc"));
    bundled
        .into_iter()
        .chain(system)
        .find_map(|path| fs::read(path).ok().map(|bytes| (bytes, 0)))
}

#[cfg(not(target_os = "windows"))]
fn load_cjk_font() -> Option<(Vec<u8>, u32)> {
    [
        ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 2),
        (
            "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
            0,
        ),
    ]
    .into_iter()
    .find_map(|(path, index)| fs::read(path).ok().map(|bytes| (bytes, index)))
}

fn draw_check(painter: &egui::Painter, center: egui::Pos2, color: Color32, scale: f32) {
    painter.line_segment(
        [
            center + vec2(-6.0, 0.0) * scale,
            center + vec2(-2.0, 4.0) * scale,
        ],
        Stroke::new(2.1, color),
    );
    painter.line_segment(
        [
            center + vec2(-2.0, 4.0) * scale,
            center + vec2(7.0, -5.0) * scale,
        ],
        Stroke::new(2.1, color),
    );
}

fn task_row_height() -> f32 {
    if palette().compact { 48. } else { 68. }
}

struct TaskRowState {
    neighbors: [Option<i64>; 2],
    selecting: bool,
    sortable: bool,
    selected: bool,
    busy: bool,
    details: RowDetails,
}

#[derive(Clone, Copy, Default)]
struct RowDetails {
    draft: bool,
    project_view: bool,
}

fn row_check(rect: Rect) -> Rect {
    Rect::from_center_size(pos2(rect.left() + 22.0, rect.center().y), vec2(27., 43.))
}

fn task_row(
    ui: &mut Ui,
    task: &Task,
    project: &Project,
    today: &str,
    position: usize,
    state: TaskRowState,
) -> Option<RowAction> {
    let (row, _) = ui.allocate_exact_size(
        vec2(ui.available_width(), task_row_height()),
        Sense::hover(),
    );
    let rect = row.shrink2(vec2(5.0, 1.0));
    let check = row_check(rect);
    let grip = ui
        .interact(
            Rect::from_min_max(row.min, pos2(check.left(), row.bottom())),
            ui.id().with(("grip", task.id)),
            Sense::drag(),
        )
        .on_hover_cursor(egui::CursorIcon::Grab);
    let body = Rect::from_min_max(pos2(check.right(), rect.top()), rect.max);
    let choose = ui
        .interact(
            body,
            ui.id().with(("task", task.id)),
            Sense::click_and_drag(),
        )
        .on_hover_cursor(egui::CursorIcon::Grab);
    choose.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            !state.busy,
            state.selected,
            &task.fields.title,
        )
    });
    if !state.busy && (!state.selecting || state.selected) {
        drag::list_source(&choose, task, row, state.selecting);
        drag::list_source(&grip, task, row, state.selecting);
        if !state.selecting {
            choose.context_menu(|ui| drag::row_options(ui, task, project, state.neighbors));
        }
    }
    if state.sortable
        && drag::dragging(ui.ctx())
        && let Some(pos) = ui.ctx().pointer_hover_pos()
    {
        drag::target(ui, row, Destination::Row(task.id, pos.y > row.center().y));
    }
    let completed = task.completed();
    let toggle = ui
        .interact(check, ui.id().with(("complete", task.id)), Sense::click())
        .on_hover_text(if state.selecting {
            "切换选择"
        } else if completed {
            "恢复待办"
        } else {
            "标记完成"
        });
    toggle.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Checkbox,
            !state.busy,
            if state.selecting {
                state.selected
            } else {
                completed
            },
            format!(
                "{}  {}",
                task.fields.title,
                priority_name(task.fields.priority)
            ),
        )
    });
    let show_actions = !state.busy && !state.selecting && !drag::dragging(ui.ctx());
    let more = ui.interact(
        Rect::from_center_size(rect.right_center() - vec2(12., 0.), vec2(23., 31.)),
        ui.id().with(("row_actions", task.id)),
        if !state.busy {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    more.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, !state.busy, "更多操作")
    });
    if show_actions {
        egui::Popup::menu(&more).show(|ui| drag::row_options(ui, task, project, state.neighbors));
        if let Some(hit) = stages::stage_rect(rect, task, project) {
            let button = ui
                .interact(hit, ui.id().with(("stage", task.id)), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(format!("修改状态 · {}", task.status()));
            button.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::WidgetType::Button,
                    true,
                    format!("修改状态 · {}", task.status()),
                )
            });
            style::focus_ring(ui, &button, hit, 8);
            egui::Popup::menu(&button).show(|ui| {
                if let Some(destination) = stages::choose(ui, project, Some(task.status())) {
                    drag::request(ui, task, destination);
                }
            });
        }
    }
    let date = if show_actions && rect.width() >= 292. {
        let hit = due_rect(rect, task);
        let button = ui
            .interact(
                hit,
                ui.id().with(("row_date", task.id)),
                Sense::click_and_drag(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        drag::source(&button, task, row);
        button.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                true,
                format!(
                    "截止日期 {}",
                    task.fields.due.as_deref().unwrap_or("未设置")
                ),
            )
        });
        drag::date_menu(&button, task);
        Some(button)
    } else {
        None
    };
    let hover = style::transition(
        ui.ctx(),
        choose.id.with("hover"),
        ui.rect_contains_pointer(row) && !drag::dragging(ui.ctx()),
    );
    if let Some(amount) = drag::landing(ui.ctx(), task.id) {
        ui.painter()
            .rect_filled(rect, 8, palette().accent.gamma_multiply(amount * 0.16));
    }
    let lifted = drag::lifted(ui.ctx(), task.id)
        || (state.selecting && state.selected && drag::dragging(ui.ctx()));
    let selected = style::transition(ui.ctx(), choose.id.with("highlight"), state.selected);
    if lifted {
        ui.painter()
            .rect_filled(rect, 8, palette().side.gamma_multiply(0.62));
    } else if selected > 0. || hover > 0.0 {
        let background = palette()
            .side
            .lerp_to_gamma(palette().selected, selected)
            .gamma_multiply(selected.max(hover * 0.75));
        ui.painter().rect_filled(rect, 10, background);
    }
    style::focus_ring(ui, &choose, rect, 9);
    style::focus_ring(ui, &toggle, check.shrink2(vec2(0., 8.)), 7);
    if selected > 0. && !state.selecting {
        ui.painter().rect_filled(
            Rect::from_center_size(rect.left_center() + vec2(2., 0.), vec2(3., 32. * selected)),
            2,
            palette().accent.gamma_multiply(selected),
        );
    }
    if !state.selected && hover > 0. && !drag::dragging(ui.ctx()) {
        for x in [2., 6.] {
            for y in [-4., 0., 4.] {
                ui.painter().circle_filled(
                    pos2(rect.left() + x, rect.center().y + y),
                    1.,
                    palette().muted.gamma_multiply(hover),
                );
            }
        }
    }
    let mut painter = ui.painter().clone();
    if lifted {
        painter.set_opacity(0.26);
    }
    let clipped = paint_task_contents(
        &painter,
        rect,
        task,
        project,
        today,
        state.details,
        toggle.hovered(),
    );
    if state.selecting {
        let center = rect.right_center() - vec2(13., 0.);
        if state.selected {
            painter.circle_filled(center, 8., palette().accent);
            draw_check(&painter, center, palette().on_accent, 0.64);
        } else {
            painter.circle_stroke(center, 7., Stroke::new(1., palette().muted));
        }
    } else {
        if let Some(button) = date {
            if task.fields.due.is_none() && hover > 0. {
                let pill = button.rect;
                painter.rect_filled(pill, 6, palette().selected.gamma_multiply(hover));
                painter.text(
                    pill.center(),
                    Align2::CENTER_CENTER,
                    "设日期",
                    FontId::proportional(11.5),
                    palette().accent.gamma_multiply(hover),
                );
            }
            if button.hovered()
                || button.has_focus()
                || egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&button))
            {
                painter.rect_stroke(
                    button.rect,
                    6,
                    Stroke::new(1., palette().accent),
                    egui::StrokeKind::Inside,
                );
            }
        }
        let active = more.hovered() || more.has_focus();
        style::focus_ring(ui, &more, more.rect, 8);
        more.clone()
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("更多操作");
        if active {
            painter.circle_filled(rect.right_center() - vec2(12., 0.), 11., palette().selected);
        }
        painter.text(
            rect.right_center() - vec2(12.0, 0.0),
            Align2::CENTER_CENTER,
            "···",
            FontId::proportional(16.0),
            if state.selected {
                palette().accent
            } else {
                palette().muted
            },
        );
    }

    if !drag::dragging(ui.ctx())
        && choose.hovered()
        && choose
            .hover_pos()
            .is_some_and(|pos| rect.width() < 292. || pos.x < due_rect(rect, task).left())
        && (clipped
            || !task.fields.notes.is_empty()
            || task.fields.priority < 4
            || task.fields.labels.len() > 1)
    {
        choose.clone().on_hover_ui(|ui| {
            ui.set_max_width(320.);
            if clipped {
                ui.label(&task.fields.title);
            }
            if task.fields.priority < 4 {
                field_label(
                    ui,
                    &format!("{}优先级", priority_name(task.fields.priority)),
                );
            }
            if task.fields.labels.len() > 1 {
                field_label(ui, &format!("#{}", task.fields.labels.join("  #")));
            }
            if !task.fields.notes.is_empty() {
                ui.label(rich::snippet(&task.fields.notes));
            }
        });
    }
    if !state.busy && (toggle.clicked() || state.selecting && more.clicked()) {
        Some(RowAction::Toggle(position))
    } else if !state.busy && choose.clicked() {
        Some(RowAction::Open(position))
    } else {
        None
    }
}

fn due_rect(rect: Rect, task: &Task) -> Rect {
    let width = if task.fields.due.as_ref().is_some_and(|date| date.len() > 10) {
        99.
    } else {
        63.
    };
    Rect::from_center_size(
        pos2(rect.right() - 27. - width / 2., rect.center().y),
        vec2(width, 26.),
    )
}

fn paint_check(painter: &egui::Painter, task: &Task, center: egui::Pos2, hover: bool) {
    let p = palette();
    let tone = if hover {
        p.accent
    } else {
        match task.fields.priority {
            1 => p.danger,
            2 => p.amber,
            3 => p.project_colors[0],
            _ => p.control,
        }
    };
    let area = Rect::from_center_size(center, vec2(18., 18.));
    if task.completed() {
        painter.rect_filled(area, 6, p.accent);
        draw_check(painter, center, p.on_accent, 0.79);
    } else {
        painter.rect(
            area,
            6,
            tone.gamma_multiply(if hover { 0.15 } else { 0.05 }),
            Stroke::new(1.45, tone),
            egui::StrokeKind::Inside,
        );
        if hover {
            draw_check(painter, center, p.accent, 0.72);
        }
    }
}

fn paint_task_contents(
    painter: &egui::Painter,
    rect: Rect,
    task: &Task,
    project: &Project,
    today: &str,
    details: RowDetails,
    toggle_hovered: bool,
) -> bool {
    let completed = task.completed();
    let check = row_check(rect);
    paint_check(painter, task, check.center(), toggle_hovered);

    let left = check.right() + 10.0;
    let narrow = rect.width() < 292.;
    let badge = stages::stage_rect(rect, task, project);
    if let Some(area) = badge {
        stages::paint_stage(painter, area, project, task);
    }
    let right = if narrow {
        (rect.right() - 24.).max(left)
    } else {
        (badge.unwrap_or_else(|| due_rect(rect, task)).left() - 7.).max(left)
    };
    let title = task.fields.title.lines().next().unwrap_or_default();
    // Show at most two short pieces of context. Full notes, tags and
    // priority are still available on hover, in search and in the drawer.
    let show_project = !details.project_view && project.id != INBOX_ID && !narrow;
    let mut meta = if show_project {
        project.name.clone()
    } else {
        String::new()
    };
    let mut add_detail = |detail: &str| {
        if !meta.is_empty() {
            meta.push_str(" · ");
        }
        meta.push_str(detail);
    };
    if narrow && let Some(day) = task.due_day() {
        add_detail(if day == today {
            "今天"
        } else {
            day.get(5..).unwrap_or(day)
        });
    }
    if details.draft {
        add_detail("有草稿");
    } else if badge.is_none() && task.fields.stage.is_some() && !completed {
        add_detail(task.status());
    } else if !narrow && !palette().compact {
        if let Some(tag) = task.fields.labels.first() {
            add_detail(&format!("#{tag}"));
        } else if !show_project && !task.fields.notes.is_empty() {
            add_detail(&rich::snippet(&task.fields.notes));
        }
    }
    let compact = palette().compact;
    let title_y = if meta.is_empty() {
        rect.center().y
    } else {
        rect.center().y - if compact { 9. } else { 11. }
    };
    let clipped = style::paint_line(
        painter,
        Rect::from_min_max(pos2(left, title_y - 12.0), pos2(right, title_y + 12.0)),
        title,
        if compact { 14.5 } else { 16. },
        if completed {
            palette().muted
        } else {
            palette().ink
        },
    );

    if !meta.is_empty() {
        let mut meta_left = left;
        let baseline = rect.center().y + if compact { 10. } else { 12. };
        if show_project {
            let color = style::project_color(project.id);
            painter.circle_filled(pos2(left + 3.0, baseline), 3.0, color);
            meta_left += 11.0;
        }
        style::paint_line(
            painter,
            Rect::from_min_max(
                pos2(meta_left, baseline - 9.),
                pos2(right.max(meta_left), baseline + 9.),
            ),
            &meta,
            if compact { 12. } else { 12.5 },
            palette().muted,
        );
    }

    if !narrow && let Some(due) = task.due_day() {
        let due_text = if due == today {
            "今天".to_owned()
        } else {
            due.get(5..10).unwrap_or(due).replace('-', "/")
        };
        let label = task
            .fields
            .due
            .as_deref()
            .and_then(|value| value.get(11..16))
            .map_or_else(|| due_text.clone(), |time| format!("{due_text} {time}"));
        let (ink, fill) = if !completed && due < today {
            (palette().danger, palette().danger_bg)
        } else if !completed && due == today {
            (palette().amber, palette().amber_bg)
        } else {
            (palette().muted, palette().side)
        };
        let pill = due_rect(rect, task);
        painter.rect_filled(pill, 6, fill);
        painter.text(
            pill.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(12.5),
            ink,
        );
    }
    clipped || title.len() < task.fields.title.len()
}

#[cfg(test)]
mod redesign_tests {
    use super::*;

    #[test]
    fn display_dates_round_trip_without_losing_seconds_or_offsets() {
        for value in [
            "2026-12-25",
            "2026-12-25T11:30:00",
            "2026-12-25T11:30:05",
            "2026-12-25T11:30:00+08:00",
        ] {
            assert_eq!(
                normalize_due(&editable_due(value)).unwrap(),
                normalize_due(value).unwrap()
            );
        }
        assert_eq!(editable_due("2026-12-25T11:30:00"), "2026-12-25 11:30");
    }
}
