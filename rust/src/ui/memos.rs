use crate::ui::{art, palette, rich, style};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use chrono::{DateTime, Local};
use eframe::egui::{
    self, Align, Button, Color32, Context, Frame, Layout, Margin, Rect, RichText, Sense, TextEdit,
    Ui, ViewportCommand, pos2, vec2,
};

use crate::memos::{self, Event, Memo, Request, Summary, Text, Version, Worker};

use super::{
    Icon, Shortcut, Shortcuts, icon_button, page_frame, page_heading, paint_icon, primary_button,
    text_line,
};

const MEMO_ROW: f32 = 62.;
const SAVE_DELAY: Duration = Duration::from_millis(650);
const SEARCH_DELAY: Duration = Duration::from_millis(170);

#[derive(Default)]
struct Draft {
    version: Option<Version>,
    updated_at: Option<String>,
    text: Text,
    saved: Text,
}

impl Draft {
    fn from_memo(memo: Memo) -> Self {
        Self {
            version: Some(memo.version),
            updated_at: Some(memo.updated_at),
            saved: memo.text.clone(),
            text: memo.text,
        }
    }

    fn dirty(&self) -> bool {
        self.text != self.saved
    }
}

#[derive(Clone, Copy)]
enum Destination {
    New,
    Open(i64),
    Close,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Write {
    Saving,
    Deleting,
}

pub(super) struct Memos {
    database: PathBuf,
    worker: Option<Worker>,
    summaries: Vec<Summary>,
    locate: Option<i64>,
    open_first: bool,
    find_results: Option<(String, Result<Vec<Summary>, String>)>,
    listed: bool,
    refresh_list: bool,
    refresh_selected: bool,
    query: String,
    search_at: Option<Instant>,
    opening: Option<i64>,
    draft: Option<Draft>,
    save_at: Option<Instant>,
    writing: Option<Write>,
    after_save: Option<Destination>,
    focus_title: bool,
    confirm_delete: bool,
    preview: bool,
    source: bool,
    live: rich::live::Live,
    editor_generation: u64,
    confirm_discard: bool,
    copied_until: Option<Instant>,
    writing_only: bool,
    error: Option<String>,
}

impl Memos {
    pub fn new(task_database: &Path) -> Self {
        Self {
            database: memos::database_for(task_database),
            worker: None,
            summaries: Vec::new(),
            locate: None,
            open_first: false,
            find_results: None,
            listed: false,
            refresh_list: false,
            refresh_selected: false,
            query: String::new(),
            search_at: None,
            opening: None,
            draft: None,
            save_at: None,
            writing: None,
            after_save: None,
            focus_title: false,
            confirm_delete: false,
            preview: false,
            source: false,
            live: Default::default(),
            editor_generation: 0,
            confirm_discard: false,
            copied_until: None,
            writing_only: false,
            error: None,
        }
    }

    pub(super) fn find(&mut self, ctx: &Context, query: &str) {
        if self.worker.is_none() {
            self.connect(ctx);
        }
        self.find_results = None;
        if self.worker.is_some() {
            self.send(Request::Find(query.to_owned()));
        }
    }

    pub(super) fn results(&self, query: &str) -> Result<Option<&[Summary]>, &str> {
        if self.worker.is_none()
            && let Some(error) = self.error.as_deref()
        {
            return Err(error);
        }
        match &self.find_results {
            Some((key, result)) if key == query => {
                result.as_deref().map(Some).map_err(String::as_str)
            }
            _ => Ok(None),
        }
    }

    pub(super) fn open_result(&mut self, ctx: &Context, id: i64) {
        self.locate = Some(id);
        if !self.query.is_empty() {
            self.query.clear();
            self.list();
        }
        self.go(ctx, Destination::Open(id));
    }

    fn connect(&mut self, ctx: &Context) {
        match memos::start_worker(self.database.clone(), ctx.clone()) {
            Ok(worker) => {
                self.worker = Some(worker);
                self.error = None;
                self.refresh_list = true;
                ctx.request_repaint();
            }
            Err(error) => self.error = Some(format!("无法打开备忘录（{error}）")),
        }
    }

    fn send(&mut self, request: Request) -> bool {
        if self
            .worker
            .as_ref()
            .is_some_and(|worker| worker.requests.send(request).is_ok())
        {
            true
        } else {
            self.error = Some("备忘录数据库已断开".into());
            self.worker = None;
            false
        }
    }

    fn list(&mut self) {
        self.search_at = None;
        self.send(Request::List(self.query.clone()));
    }

    fn dirty(&self) -> bool {
        self.draft.as_ref().is_some_and(Draft::dirty)
    }

    fn selected(&self) -> Option<i64> {
        self.draft
            .as_ref()
            .and_then(|draft| draft.version)
            .map(|version| version.id)
    }

    pub fn poll(&mut self, ctx: &Context, finding: bool) {
        if !finding {
            self.find_results = None;
        }
        while let Some(event) = self
            .worker
            .as_ref()
            .and_then(|worker| worker.events.try_recv().ok())
        {
            match event {
                Event::Found(query, result) if finding => {
                    self.find_results = Some((query, result));
                }
                Event::Listed(query, result) if query == self.query => match result {
                    Ok(summaries) => {
                        self.summaries = summaries;
                        self.listed = true;
                        if std::mem::take(&mut self.open_first)
                            && let Some(item) = self.summaries.first()
                        {
                            self.go(ctx, Destination::Open(item.id));
                        }
                    }
                    Err(error) => {
                        self.open_first = false;
                        self.error = Some(error);
                    }
                },
                Event::Opened(id, result) if Some(id) == self.opening => {
                    self.opening = None;
                    match result {
                        Ok(memo) => self.draft = Some(Draft::from_memo(memo)),
                        Err(error) => self.error = Some(error),
                    }
                }
                Event::ExternalChange => {
                    self.refresh_list = true;
                    self.refresh_selected = true;
                }
                Event::Refreshed(version, result)
                    if self.writing.is_none()
                        && self.opening.is_none()
                        && !self.dirty()
                        && self.draft.as_ref().and_then(|draft| draft.version) == Some(version) =>
                {
                    match result {
                        Ok(Some(memo)) => {
                            self.editor_generation += 1;
                            self.live = Default::default();
                            self.draft = Some(Draft::from_memo(memo));
                        }
                        Ok(None) => {}
                        Err(error) => self.error = Some(error),
                    }
                }
                Event::Saved(result) => {
                    self.writing = None;
                    match result {
                        Ok(memo) => {
                            if let Some(draft) = &mut self.draft {
                                if draft.version.is_none() {
                                    self.locate = Some(memo.version.id);
                                }
                                draft.version = Some(memo.version);
                                draft.updated_at = Some(memo.updated_at);
                                draft.saved = memo.text;
                            }
                            self.list();
                            self.finish_save(ctx);
                        }
                        Err(error) => self.write_failed(error),
                    }
                }
                Event::Deleted(result) => {
                    self.writing = None;
                    match result {
                        Ok(()) => {
                            self.draft = None;
                            self.list();
                            self.finish_save(ctx);
                        }
                        Err(error) => self.write_failed(error),
                    }
                }
                Event::Unavailable(error) => {
                    self.worker = None;
                    self.opening = None;
                    self.writing = None;
                    self.write_failed(error);
                }
                _ => {}
            }
        }
    }

    fn finish_save(&mut self, ctx: &Context) {
        if let Some(destination) = self.after_save.take() {
            self.go(ctx, destination);
        }
    }

    fn write_failed(&mut self, error: String) {
        self.save_at = None;
        self.after_save = None;
        self.error = Some(error);
    }

    fn save(&mut self) {
        if self.writing.is_some() {
            return;
        }
        self.save_at = None;
        if let Some(draft) = self.draft.as_ref().filter(|draft| draft.dirty()) {
            let request = Request::Save(draft.version, draft.text.clone());
            self.error = None;
            if self.send(request) {
                self.writing = Some(Write::Saving);
            } else {
                self.after_save = None;
            }
        }
    }

    pub(super) fn escape(&mut self) {
        if self.confirm_delete {
            self.confirm_delete = false;
        } else if self.confirm_discard {
            self.confirm_discard = false;
        } else if self.writing_only {
            self.writing_only = false;
            self.locate = self.selected();
        } else if !self.query.is_empty() {
            self.query.clear();
            self.open_first = false;
            self.locate = self.selected();
            self.list();
        }
    }

    fn go(&mut self, ctx: &Context, destination: Destination) {
        self.open_first = false;
        if self.writing.is_some() || self.dirty() {
            self.after_save = Some(destination);
            self.save();
            return;
        }
        self.confirm_delete = false;
        self.confirm_discard = false;
        self.copied_until = None;
        self.error = None;
        match destination {
            Destination::New => {
                if !self.query.is_empty() {
                    self.query.clear();
                    self.list();
                }
                self.preview = false;
                self.source = false;
                self.live = Default::default();
                self.editor_generation += 1;
                self.opening = None;
                self.draft = Some(Draft::default());
                self.focus_title = true;
            }
            Destination::Open(id) => {
                if self.selected() != Some(id) && self.send(Request::Open(id)) {
                    self.preview = false;
                    self.source = false;
                    self.live = Default::default();
                    self.editor_generation += 1;
                    self.draft = None;
                    self.opening = Some(id);
                }
            }
            Destination::Close => ctx.send_viewport_cmd(ViewportCommand::Close),
        }
    }

    pub fn handle_close(&mut self, ctx: &Context) -> bool {
        if ctx.input(|input| input.viewport().close_requested())
            && (self.dirty() || self.writing.is_some())
        {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.go(ctx, Destination::Close);
            true
        } else {
            false
        }
    }

    pub fn tick(&mut self, ctx: &Context) {
        if let Some(at) = self.search_at {
            let delay = at.saturating_duration_since(Instant::now());
            if delay.is_zero() {
                self.list();
            } else {
                ctx.request_repaint_after(delay);
            }
        }
        if let Some(at) = self.save_at
            && self.writing.is_none()
        {
            let delay = at.saturating_duration_since(Instant::now());
            if delay.is_zero() {
                self.save();
            } else {
                ctx.request_repaint_after(delay);
            }
        }
    }

    pub fn show(
        &mut self,
        ctx: &Context,
        keymap: &Shortcuts,
        ime: &super::ImeInput,
        blocked: bool,
    ) {
        if self.worker.is_none() && self.error.is_none() {
            self.connect(ctx);
        }
        if self.worker.is_some() && self.refresh_list {
            self.refresh_list = false;
            self.list();
        }
        if self.worker.is_some()
            && self.refresh_selected
            && self.writing.is_none()
            && self.opening.is_none()
            && !self.dirty()
        {
            self.refresh_selected = false;
            if let Some(version) = self.draft.as_ref().and_then(|draft| draft.version) {
                self.send(Request::Refresh(version));
            }
        }
        let actions = !blocked && !keymap.is_open();
        let enter = actions && ctx.input(|i| ime.plain_enter(&i.events));
        if actions && self.worker.is_some() && keymap.consume(ctx, Shortcut::NewTask) {
            self.go(ctx, Destination::New);
        }
        let insert = actions
            && !ime.composing_this_frame()
            && self.writing != Some(Write::Deleting)
            && self.after_save.is_none()
            && keymap.consume(ctx, Shortcut::CodeBlock);
        if insert {
            if self.draft.is_none() && self.opening.is_none() && self.worker.is_some() {
                self.go(ctx, Destination::New);
            }
            self.preview = false;
            self.focus_title = false;
        }
        if actions && self.draft.is_some() && keymap.consume(ctx, Shortcut::MemoPreview) {
            self.preview = !self.preview;
            if !self.preview && !self.source {
                self.live.focus();
            }
        }
        let input = rich::live::Options {
            insert,
            composing: ime.composing_this_frame() || !actions,
            shortcut: &keymap.label(Shortcut::CodeBlock),
            limit: usize::MAX,
        };
        let search_focus = actions && keymap.consume(ctx, Shortcut::Search);
        if search_focus || (self.draft.is_none() && self.opening.is_none()) {
            self.writing_only = false;
        }
        let save = actions && keymap.consume(ctx, Shortcut::SaveTask);
        egui::CentralPanel::default()
            .frame(page_frame())
            .show(ctx, |ui| {
                style::page_transition(ui, super::View::Memos);
                let caption = format!("{} 条", self.summaries.len());
                page_heading(
                    ui,
                    "备忘录",
                    self.listed.then_some(caption.as_str()),
                    |ui| {
                        if ui
                            .add_enabled(self.worker.is_some(), primary_button("＋ 新建备忘录"))
                            .on_hover_text(keymap.label(Shortcut::NewTask))
                            .clicked()
                        {
                            self.go(ctx, Destination::New);
                        }
                    },
                );
                ui.add_space(12.0);
                if let Some(error) = self.error.clone() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(error).color(palette().danger));
                        if self.worker.is_none() && ui.button("重新连接").clicked() {
                            self.connect(ctx);
                        }
                        if self.dirty()
                            && self.selected().is_some()
                            && ui.button("另存一条").clicked()
                        {
                            if let Some(draft) = &mut self.draft {
                                draft.version = None;
                                draft.updated_at = None;
                                draft.saved = Text::default();
                            }
                            self.save();
                        }
                        if self.dirty() && self.writing.is_none() {
                            if self.confirm_discard {
                                if ui.small_button("取消").clicked() {
                                    self.confirm_discard = false;
                                }
                                if ui.small_button("确认放弃改动").clicked() {
                                    if let Some(draft) = &mut self.draft {
                                        draft.text = draft.saved.clone();
                                    }
                                    self.confirm_discard = false;
                                    self.save_at = None;
                                    self.refresh_selected = true;
                                    if self.worker.is_some() {
                                        self.error = None;
                                    }
                                }
                            } else if ui.small_button("放弃改动").clicked() {
                                self.confirm_discard = true;
                            }
                        }
                    });
                    ui.add_space(7.0);
                }
                let list_width = (ui.available_width() * 0.29).clamp(171.0, 295.0);
                ui.horizontal_top(|ui| {
                    let height = ui.available_height();
                    let t =
                        style::expansion(ctx, ui.id().with("memo_list_width"), !self.writing_only);
                    if t > 0. {
                        let start = ui.next_widget_position();
                        let rect = Rect::from_min_size(
                            start - vec2((1. - t) * list_width, 0.),
                            vec2(list_width, height),
                        );
                        let mut list = ui.new_child(
                            egui::UiBuilder::new()
                                .id_salt("memo_list")
                                .max_rect(rect)
                                .layout(Layout::top_down(Align::Min)),
                        );
                        list.shrink_clip_rect(Rect::from_min_max(start, rect.max));
                        if self.writing_only {
                            list.visuals_mut().disabled_alpha = 1.;
                            list.disable();
                        }
                        style::sheet()
                            .inner_margin(Margin::same(9))
                            .show(&mut list, |ui| {
                                ui.set_min_width((list_width - 20.0).max(1.0));
                                ui.set_min_height((height - 20.0).max(1.0));
                                self.show_list(ui, search_focus, enter);
                            });
                        ui.add_space(((list_width + 13.) * t).round());
                    }
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        style::sheet()
                            .inner_margin(Margin::same(14))
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.set_min_height((height - 29.0).max(1.0));
                                self.show_editor(ui, save, keymap, enter, input);
                            });
                    });
                });
            });
    }

    fn show_list(&mut self, ui: &mut Ui, search_focus: bool, enter: bool) {
        let mut submit = false;
        let changed = Frame::new()
            .fill(palette().canvas)
            .stroke(egui::Stroke::new(1.0, palette().border))
            .corner_radius(7)
            .inner_margin(Margin::symmetric(6, 4))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (icon, _) = ui.allocate_exact_size(vec2(17.0, 25.0), Sense::hover());
                    paint_icon(ui.painter(), Icon::Search, icon.center(), palette().muted);
                    let has_query = !self.query.is_empty();
                    let width =
                        (ui.available_width() - if has_query { 34.0 } else { 0.0 }).max(40.0);
                    let input = ui.add_sized(
                        [width, 25.0],
                        TextEdit::singleline(&mut self.query)
                            .id_salt("memo_search")
                            .return_key(None)
                            .hint_text(RichText::new("搜索备忘录").weak())
                            .frame(false),
                    );
                    submit = enter && input.has_focus();
                    if search_focus {
                        input.request_focus();
                    }
                    if has_query && icon_button(ui, Icon::Close, "清除搜索").clicked() {
                        self.query.clear();
                        return true;
                    }
                    input.changed()
                })
                .inner
            })
            .inner;
        if changed {
            self.open_first = false;
            self.listed = false;
            self.locate = None;
            self.search_at = Some(Instant::now() + SEARCH_DELAY);
        }
        if submit && self.worker.is_some() {
            if self.listed {
                if let Some(first) = self.summaries.first() {
                    self.go(ui.ctx(), Destination::Open(first.id));
                }
            } else {
                self.open_first = true;
                self.list();
            }
        }
        ui.add_space(8.0);
        if !self.listed || self.summaries.is_empty() {
            let message = if !self.listed && self.worker.is_some() {
                "正在读取备忘录"
            } else if self.query.trim().is_empty() {
                "还没有备忘录"
            } else {
                "没有匹配的备忘录"
            };
            ui.label(RichText::new(message).color(palette().muted));
            return;
        }
        let mut selected = None;
        let query = self.query.trim().to_lowercase();
        let mut scroll = egui::ScrollArea::vertical().id_salt("memos_list");
        if let Some(id) = self.locate
            && let Some(i) = self.summaries.iter().position(|item| item.id == id)
        {
            let y =
                (MEMO_ROW + ui.spacing().item_spacing.y) * i as f32 - ui.available_height() * 0.4;
            scroll = scroll.vertical_scroll_offset(y.max(0.));
            self.locate = None;
        } else if changed {
            scroll = scroll.vertical_scroll_offset(0.);
        }
        scroll.show_rows(ui, MEMO_ROW, self.summaries.len(), |ui, rows| {
            for index in rows {
                let memo = &self.summaries[index];
                let (rect, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), MEMO_ROW), Sense::hover());
                let response = ui
                    .interact(rect, ui.id().with(memo.id), Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                response.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::WidgetType::SelectableLabel,
                        true,
                        self.selected() == Some(memo.id),
                        &memo.title,
                    )
                });
                let active = style::transition(
                    ui.ctx(),
                    response.id.with("active"),
                    self.selected() == Some(memo.id),
                );
                let hover =
                    style::transition(ui.ctx(), response.id.with("hover"), response.hovered());
                let p = palette();
                if active > 0. || hover > 0. {
                    ui.painter().rect_filled(
                        rect,
                        10,
                        p.side
                            .lerp_to_gamma(p.selected, active)
                            .gamma_multiply(active.max(hover)),
                    );
                }
                style::focus_ring(ui, &response, rect, 9);
                if self.selected() == Some(memo.id) {
                    ui.painter().rect_filled(
                        Rect::from_center_size(rect.left_center() + vec2(2., 0.), vec2(3., 38.)),
                        2,
                        palette().accent,
                    );
                }
                let title = if memo.title.trim().is_empty() {
                    "无标题"
                } else {
                    &memo.title
                };
                let when = DateTime::parse_from_rfc3339(&memo.updated_at).map(|d| {
                    let t = d.with_timezone(&Local);
                    if t.date_naive() == Local::now().date_naive() {
                        t.format("%H:%M").to_string()
                    } else {
                        t.format("%m/%d").to_string()
                    }
                });
                let mut header = rect;
                if rect.width() >= 200.
                    && let Ok(when) = when
                {
                    header.max.x -= 46.;
                    ui.painter().text(
                        rect.right_top() + vec2(-11., 19.),
                        egui::Align2::RIGHT_CENTER,
                        when,
                        egui::FontId::proportional(12.),
                        p.muted,
                    );
                }
                memo_line(
                    ui,
                    header,
                    10.,
                    title,
                    p.ink.lerp_to_gamma(p.accent, active),
                    15.,
                );
                memo_line(
                    ui,
                    rect,
                    34.,
                    &super::finder::excerpt(&memo.preview, &query),
                    p.muted,
                    13.,
                );
                if response
                    .on_hover_ui(|ui| {
                        ui.set_max_width(300.);
                        ui.label(title);
                        if let Ok(time) = DateTime::parse_from_rfc3339(&memo.updated_at) {
                            ui.label(
                                RichText::new(
                                    time.with_timezone(&Local)
                                        .format("%Y-%m-%d %H:%M")
                                        .to_string(),
                                )
                                .size(12.)
                                .color(p.muted),
                            );
                        }
                    })
                    .clicked()
                {
                    selected = Some(memo.id);
                }
            }
        });
        if let Some(id) = selected {
            self.go(ui.ctx(), Destination::Open(id));
        }
    }

    fn show_editor(
        &mut self,
        ui: &mut Ui,
        save: bool,
        keymap: &Shortcuts,
        enter: bool,
        input: rich::live::Options<'_>,
    ) {
        let Some(draft) = &mut self.draft else {
            ui.vertical_centered(|ui| {
                ui.add_space(((ui.available_height() - 218.) / 2.).max(2.));
                if self.opening.is_some() {
                    ui.spinner();
                    ui.label("正在读取正文");
                    return;
                }
                if ui.available_height() > 175. {
                    art::paper(ui, true);
                }
                ui.add_space(10.);
                ui.label(style::heading(
                    if self.summaries.is_empty() {
                        "写下第一条备忘录"
                    } else {
                        "选择一条备忘录"
                    },
                    19.,
                ));
                ui.add_space(8.);
                if ui
                    .add_enabled(
                        self.worker.is_some(),
                        Button::new("开始记录").min_size(vec2(105., 35.)),
                    )
                    .on_hover_text(format!(
                        "{} 新建，{} 插入代码块",
                        keymap.label(Shortcut::NewTask),
                        keymap.label(Shortcut::CodeBlock)
                    ))
                    .clicked()
                {
                    self.go(ui.ctx(), Destination::New);
                }
            });
            return;
        };
        style::reveal(ui, (self.editor_generation, self.preview, self.source));
        let mut save_now = save;
        let mut delete = None;
        let is_dirty = draft.dirty();
        let can_copy = !draft.text.body.as_str().is_empty();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.;
            ui.spacing_mut().button_padding = vec2(8., 6.);
            if icon_button(
                ui,
                Icon::Panel,
                if self.writing_only {
                    "展开备忘录列表"
                } else {
                    "收起备忘录列表"
                },
            )
            .clicked()
            {
                self.writing_only = !self.writing_only;
                self.locate = draft.version.map(|v| v.id);
                ui.ctx().request_repaint();
            }
            if ui
                .selectable_label(!self.preview && !self.source, "编辑")
                .on_hover_text("直接在正文里编辑代码块")
                .clicked()
            {
                self.preview = false;
                self.source = false;
                self.live.focus();
            }
            ui.selectable_value(&mut self.preview, true, "预览")
                .on_hover_text(keymap.label(Shortcut::MemoPreview));
            if ui
                .selectable_label(!self.preview && self.source, "源码")
                .on_hover_text("编辑完整 Markdown，包括代码围栏")
                .clicked()
            {
                self.source = true;
                self.preview = false;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let copied = self
                    .copied_until
                    .is_some_and(|until| until > Instant::now());
                if ui
                    .add_enabled(
                        can_copy,
                        Button::new(
                            RichText::new(if copied { "已复制" } else { "复制正文" })
                                .color(palette().accent),
                        )
                        .min_size(vec2(88., 34.)),
                    )
                    .clicked()
                {
                    ui.ctx().copy_text(draft.text.body.as_str().to_owned());
                    self.copied_until = Some(Instant::now() + Duration::from_secs(2));
                    ui.ctx().request_repaint_after(Duration::from_secs(2));
                }
            });
        });
        ui.add_space(8.0);
        let editing = self.writing != Some(Write::Deleting) && self.after_save.is_none();
        let mut changed = false;
        ui.add_enabled_ui(editing, |ui| {
            ui.separator();
            let title = style::title_input(
                ui,
                ("memo_title", self.editor_generation),
                &mut draft.text.title,
                23.,
                "标题（可选）",
                usize::MAX,
            );
            if self.focus_title {
                title.request_focus();
                self.focus_title = false;
            }
            changed |= title.changed();
            ui.add_space(7.0);
            let body_id = egui::Id::new(("memo_body", self.editor_generation));
            if enter && title.has_focus() {
                ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
                self.preview = false;
                if self.source {
                    ui.memory_mut(|m| m.request_focus(body_id));
                } else {
                    self.live.focus();
                }
            }
            let footer = if self.confirm_delete { 98. } else { 57. };
            if !self.preview && !self.source {
                if self
                    .live
                    .edit(ui, body_id, &mut draft.text.body, footer, input)
                {
                    if let Some(mut state) = TextEdit::load_state(ui.ctx(), body_id) {
                        state.clear_undoer();
                        state.store(ui.ctx(), body_id);
                    }
                    changed = true;
                }
            } else {
                let mut updated = false;
                if !self.preview {
                    updated |= rich::toolbar(
                        ui,
                        body_id,
                        &mut draft.text.body,
                        input.insert,
                        input.shortcut,
                    );
                }
                let height = (ui.available_height() - footer).max(98.);
                egui::ScrollArea::vertical()
                    .id_salt(("memo_body_scroll", self.editor_generation))
                    .auto_shrink([false, false])
                    .max_height(height)
                    .show(ui, |ui| {
                        if self.preview {
                            if draft.text.body.as_str().is_empty() {
                                if ui.link("添加正文").clicked() {
                                    self.preview = false;
                                    self.live.focus();
                                }
                            } else {
                                updated |= rich::show(ui, &mut draft.text.body);
                            }
                        } else {
                            updated |= rich::editor(
                                ui,
                                body_id,
                                &mut draft.text.body,
                                ((height - 14.) / 19.).floor().max(3.) as usize,
                                usize::MAX,
                            );
                        }
                    });
                if updated {
                    self.live = Default::default();
                    changed = true;
                }
            }
            ui.separator();
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                let dirty = is_dirty || changed;
                if dirty && self.writing.is_none() {
                    save_now |= ui
                        .add(Button::new("保存").min_size(vec2(78., 30.)))
                        .on_hover_text(keymap.label(Shortcut::SaveTask))
                        .clicked();
                } else {
                    let status = match self.writing {
                        Some(Write::Saving) => "保存中…",
                        Some(Write::Deleting) => "删除中…",
                        None if draft.updated_at.is_some() => "已保存",
                        None => "草稿",
                    };
                    let label = ui.add_sized(
                        [78., 30.],
                        egui::Label::new(RichText::new(status).size(13.).color(palette().muted)),
                    );
                    if let Some(time) = &draft.updated_at
                        && let Ok(when) = DateTime::parse_from_rfc3339(time)
                    {
                        label.on_hover_text(
                            when.with_timezone(&Local)
                                .format("%Y-%m-%d %H:%M")
                                .to_string(),
                        );
                    }
                }
                if draft.version.is_some()
                    && self.writing.is_none()
                    && ui
                        .button(RichText::new("删除").color(palette().danger))
                        .clicked()
                {
                    self.confirm_delete = true;
                }
                if self.confirm_delete && self.writing.is_none() {
                    ui.label("永久删除这条备忘录？");
                    if ui.small_button("取消").clicked() {
                        self.confirm_delete = false;
                    }
                    if ui.small_button("确认删除").clicked() {
                        delete = draft.version;
                    }
                }
            });
        });
        if let Some(version) = delete {
            self.confirm_delete = false;
            self.save_at = None;
            if self.send(Request::Delete(version)) {
                self.writing = Some(Write::Deleting);
            }
        } else if save_now {
            self.save();
        } else if changed {
            self.copied_until = None;
            self.save_at = Some(Instant::now() + SAVE_DELAY);
        }
    }
}

fn memo_line(ui: &Ui, rect: Rect, top: f32, text: &str, color: Color32, size: f32) {
    let content = text.lines().next().unwrap_or_default();
    text_line(
        ui,
        Rect::from_min_max(
            pos2(rect.left() + 13.0, rect.top() + top),
            pos2(rect.right() - 8.0, rect.top() + top + 17.0),
        ),
        content,
        size,
        color,
    );
}
