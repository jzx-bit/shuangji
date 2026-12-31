use super::*;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Finder {
    pub open: bool,
    focus: bool,
    query: String,
    filter: Filter,
    cursor: usize,
    offset: f32,
    pub matches: Option<Vec<usize>>,
    lookup: Option<Instant>,
}

#[derive(Clone, Copy)]
enum Hit {
    Task(usize),
    Project(i64),
    Memo(i64),
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Filter {
    #[default]
    All,
    Open,
    Done,
    Projects,
    Memos,
}

impl Filter {
    fn task(self, done: bool) -> bool {
        match self {
            Self::All => true,
            Self::Open => !done,
            Self::Done => done,
            Self::Projects | Self::Memos => false,
        }
    }
}

// Locate the original byte range even when lowercasing expands a Unicode character.
fn hit_range(text: &str, lower: &str) -> Option<std::ops::Range<usize>> {
    if lower.is_empty() {
        return None;
    }
    let start = text.to_lowercase().find(lower)?;
    let mut mapped = 0;
    let mut first = None;
    for (i, c) in text.char_indices() {
        mapped += c.to_lowercase().map(char::len_utf8).sum::<usize>();
        if mapped > start {
            first.get_or_insert(i);
        }
        if mapped >= start + lower.len() {
            return Some(first?..i + c.len_utf8());
        }
    }
    None
}

pub(super) fn excerpt(text: &str, lower: &str) -> String {
    let Some(range) = hit_range(text, lower) else {
        return rich::snippet(text);
    };
    let before = &text[..range.start];
    let prefix = before.rsplit('\n').next().unwrap_or_default();
    let offset = prefix
        .char_indices()
        .rev()
        .nth(14)
        .map_or(0, |(i, c)| i + c.len_utf8());
    let rest = &text[range.start..];
    let tail: String = rest
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(95)
        .collect();
    format!(
        "{}{}{}",
        if offset > 0 { "…" } else { "" },
        &prefix[offset..],
        tail
    )
    .trim()
    .to_owned()
}

fn match_line(ui: &Ui, rect: Rect, text: &str, lower: &str, size: f32, color: Color32) {
    let Some(hit) = hit_range(text, lower) else {
        text_line(ui, rect, text, size, color);
        return;
    };
    let mut job = egui::text::LayoutJob::default();
    let normal = egui::TextFormat::simple(FontId::proportional(size), color);
    let mut accent = normal.clone();
    accent.color = palette().accent;
    accent.background = palette().selected;
    job.append(&text[..hit.start], 0., normal.clone());
    job.append(&text[hit.clone()], 0., accent);
    job.append(&text[hit.end..], 0., normal);
    job.wrap.max_width = rect.width();
    job.wrap.max_rows = 1;
    let galley = ui.painter().layout_job(job);
    ui.painter().with_clip_rect(rect).galley(
        rect.left_center() - vec2(0., galley.size().y / 2.),
        galley,
        color,
    );
}

impl Finder {
    pub(super) fn search_for(&mut self, text: &str) {
        self.query = text.to_owned();
        self.reset();
    }
    fn reset(&mut self) {
        self.cursor = 0;
        self.matches = None;
        self.offset = 0.;
        self.lookup = Some(Instant::now() + Duration::from_millis(120));
    }
}

impl PlanApp {
    pub(super) fn start_find(&mut self) {
        self.finder = Finder {
            open: true,
            focus: true,
            ..Default::default()
        };
    }

    pub(super) fn find_dialog(&mut self, ctx: &Context) {
        if !self.finder.open {
            return;
        }
        let mut chosen = None;
        let mut close = false;
        let id = egui::Id::new("find_all");
        let modal = egui::Modal::new(id)
            .area(egui::Modal::default_area(id).anchor(
                Align2::CENTER_TOP,
                vec2(0., (ctx.content_rect().height() * 0.115).min(100.)),
            ))
            .frame(card().inner_margin(Margin::same(16)))
            .backdrop_color(Color32::from_black_alpha(58))
            .show(ctx, |ui| {
                ui.set_width(530.);
                let navigation = if self.ime.composing_this_frame() {
                    None
                } else {
                    ctx.input_mut(|i| {
                        [Key::ArrowDown, Key::ArrowUp]
                            .into_iter()
                            .find(|key| i.consume_key(egui::Modifiers::NONE, *key))
                    })
                };
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(26., 34.), Sense::hover());
                    paint_icon(ui.painter(), Icon::Search, rect.center(), palette().accent);
                    let input = ui.add(
                        TextEdit::singleline(&mut self.finder.query)
                            .hint_text(RichText::new("搜索所有任务、项目和备忘录").weak())
                            .font(FontId::proportional(17.))
                            .frame(false)
                            .desired_width(446.)
                            .return_key(None)
                            .id_salt("global_query"),
                    );
                    if self.finder.focus {
                        input.request_focus();
                        self.finder.focus = false;
                    }
                    if input.changed() {
                        self.finder.reset();
                    }
                    close = icon_button(ui, Icon::Close, "关闭 · Esc").clicked();
                });
                ui.horizontal(|ui| {
                    ui.spacing_mut().button_padding = vec2(10., 5.);
                    ui.spacing_mut().item_spacing.x = 5.;
                    for (filter, label) in [
                        (Filter::All, "全部"),
                        (Filter::Open, "待办"),
                        (Filter::Done, "已完成"),
                        (Filter::Projects, "项目"),
                        (Filter::Memos, "备忘录"),
                    ] {
                        if ui
                            .selectable_value(&mut self.finder.filter, filter, label)
                            .clicked()
                        {
                            self.finder.reset();
                            self.finder.focus = true;
                            ctx.request_repaint();
                        }
                    }
                });
                ui.separator();
                let filter = self.finder.filter;
                let text = self.finder.query.trim();
                let query = text.to_lowercase();
                let recent = filter == Filter::All && query.is_empty();
                let want_memos = filter == Filter::Memos || (filter == Filter::All && !recent);
                if want_memos && let Some(at) = self.finder.lookup {
                    let delay = at.saturating_duration_since(Instant::now());
                    if delay.is_zero() {
                        self.memos.find(ctx, text);
                        self.finder.lookup = None;
                    } else {
                        ctx.request_repaint_after(delay);
                    }
                }
                let mut results = Vec::new();
                if filter == Filter::Projects || (filter == Filter::All && !recent) {
                    for p in &self.snapshot.projects {
                        if p.id != INBOX_ID && p.name.to_lowercase().contains(&query) {
                            results.push((
                                Hit::Project(p.id),
                                Icon::Tasks,
                                p.name.as_str(),
                                "项目",
                                "",
                            ));
                        }
                    }
                }
                let indices = self.finder.matches.get_or_insert_with(|| {
                    let tasks = &self.snapshot.tasks;
                    if recent {
                        return (0..tasks.len().min(8)).collect();
                    }
                    let mut rows: Vec<_> = tasks
                        .iter()
                        .enumerate()
                        .filter_map(|(i, t)| {
                            (filter.task(t.completed()) && t.matches_query(&query)).then_some(i)
                        })
                        .collect();
                    if !query.is_empty() {
                        rows.sort_by_cached_key(|&i| {
                            let t = &tasks[i];
                            let title = t.fields.title.to_lowercase();
                            (
                                title != query,
                                !title.starts_with(&query),
                                !title.contains(&query),
                                t.completed(),
                            )
                        });
                    }
                    rows
                });
                for &i in indices.iter() {
                    let t = &self.snapshot.tasks[i];
                    results.push((
                        Hit::Task(i),
                        if t.completed() {
                            Icon::Done
                        } else {
                            Icon::Tasks
                        },
                        t.fields.title.as_str(),
                        if t.completed() { "已完成" } else { "待办" },
                        t.fields.notes.as_str(),
                    ));
                }
                let mut pending = false;
                if want_memos {
                    match self.memos.results(text) {
                        Ok(None) => pending = true,
                        Ok(Some(items)) => {
                            for item in items {
                                let title = if item.title.trim().is_empty() {
                                    "无标题"
                                } else {
                                    item.title.as_str()
                                };
                                results.push((
                                    Hit::Memo(item.id),
                                    Icon::Memo,
                                    title,
                                    "备忘录",
                                    item.preview.as_str(),
                                ));
                            }
                        }
                        Err(error) => {
                            ui.colored_label(palette().danger, error);
                        }
                    }
                }
                if results.is_empty() {
                    ui.add_space(17.);
                    ui.vertical_centered(|ui| {
                        ui.colored_label(
                            palette().muted,
                            if pending {
                                "正在搜索…"
                            } else {
                                "没有匹配的内容"
                            },
                        );
                    });
                    ui.add_space(17.);
                    return;
                }
                if recent {
                    field_label(ui, "最近添加");
                }
                let total = results.len();
                self.finder.cursor = self.finder.cursor.min(total - 1);
                if let Some(key) = navigation {
                    let step = if key == Key::ArrowDown { 1 } else { total - 1 };
                    self.finder.cursor = (self.finder.cursor + step) % total;
                }
                if ctx.input(|input| self.ime.plain_enter(&input.events)) {
                    chosen = Some(results[self.finder.cursor].0);
                }
                let height = (ctx.content_rect().height() * 0.53).min(422.);
                let row_height = 54.;
                let gap = 2.;
                if navigation.is_some() {
                    let top = self.finder.cursor as f32 * (row_height + gap);
                    self.finder.offset = self.finder.offset.clamp(top + row_height - height, top);
                }
                let previous = ui.spacing().item_spacing.y;
                ui.spacing_mut().item_spacing.y = gap;
                let output = egui::ScrollArea::vertical()
                    .max_height(height)
                    .vertical_scroll_offset(self.finder.offset)
                    .id_salt("find_results")
                    .show_rows(ui, row_height, total, |ui, range| {
                        for i in range {
                            let (hit, icon, title, mut label, body) = results[i];
                            let mut detail = excerpt(body, &query);
                            match hit {
                                Hit::Task(index) => {
                                    let task = &self.snapshot.tasks[index];
                                    if !task.completed() && task.fields.project_id != INBOX_ID {
                                        label = &self
                                            .snapshot
                                            .projects
                                            .iter()
                                            .find(|p| p.id == task.fields.project_id)
                                            .expect("task project")
                                            .name;
                                    }
                                    let mut parts = Vec::new();
                                    if !task.completed()
                                        && let Some(name) = &task.fields.stage
                                    {
                                        parts.push(name.clone());
                                    }
                                    if let Some(due) = task.fields.due.as_deref() {
                                        parts.push(due.get(..16).unwrap_or(due).replace('T', " "));
                                    }
                                    if let Some(tag) = task
                                        .fields
                                        .labels
                                        .iter()
                                        .find(|tag| tag.to_lowercase().contains(&query))
                                    {
                                        parts.push(format!("#{tag}"));
                                    }
                                    if !detail.is_empty() {
                                        parts.push(detail);
                                    }
                                    detail = parts.join("  ·  ");
                                }
                                Hit::Project(id) => {
                                    let project =
                                        self.snapshot.projects.iter().find(|p| p.id == id).unwrap();
                                    detail = format!("{} 项待办", project.open_count);
                                }
                                Hit::Memo(_) => {}
                            }
                            let (row, response) = ui.allocate_exact_size(
                                vec2(ui.available_width(), row_height),
                                Sense::click(),
                            );
                            if i == self.finder.cursor || response.hovered() {
                                ui.painter().rect_filled(
                                    row,
                                    7,
                                    if i == self.finder.cursor {
                                        palette().selected
                                    } else {
                                        palette().side
                                    },
                                );
                            }
                            paint_icon(
                                ui.painter(),
                                icon,
                                row.left_center() + vec2(18., 0.),
                                palette().muted,
                            );
                            let show_detail = !detail.is_empty();
                            let title_rect = Rect::from_min_max(
                                row.min + vec2(38., 0.),
                                row.max - vec2(120., if show_detail { 21. } else { 0. }),
                            );
                            match_line(
                                ui,
                                title_rect,
                                title.lines().next().unwrap_or_default(),
                                &query,
                                14.,
                                palette().ink,
                            );
                            if show_detail {
                                match_line(
                                    ui,
                                    Rect::from_min_max(
                                        row.left_bottom() + vec2(38., -26.),
                                        row.right_bottom() - vec2(10., 3.),
                                    ),
                                    &detail,
                                    &query,
                                    12.,
                                    palette().muted,
                                );
                            }
                            text_line(
                                ui,
                                Rect::from_min_max(
                                    pos2(row.right() - 108., title_rect.top()),
                                    pos2(row.right() - 6., title_rect.bottom()),
                                ),
                                label,
                                12.,
                                palette().muted,
                            );
                            if response
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                chosen = Some(hit);
                            }
                        }
                    });
                self.finder.offset = output.state.offset.y;
                ui.spacing_mut().item_spacing.y = previous;
                ui.separator();
                field_label(
                    ui,
                    &format!(
                        "↑ ↓ 选择     Enter 打开     Esc 关闭       {} / {total}",
                        self.finder.cursor + 1
                    ),
                );
            });
        if modal.should_close() || close || chosen.is_some() {
            self.finder = Finder::default();
        }
        if let Some(hit) = chosen {
            self.selection.clear();
            match hit {
                Hit::Task(i) => self.reveal_task(ctx, i),
                Hit::Project(id) => {
                    self.close_editor();
                    self.select_view(View::Project(id));
                    self.search.clear();
                    self.refresh_rows();
                }
                Hit::Memo(id) => {
                    self.select_view(View::Memos);
                    self.memos.open_result(ctx, id);
                }
            }
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_matches_are_bounded_and_unicode_safe() {
        let source = "前言\n需要查看的 PROJECT 记录\n下一行";
        assert_eq!(excerpt(source, "project"), "需要查看的 PROJECT 记录");
        let s = "İstanbul 设计";
        assert_eq!(&s[hit_range(s, "设计").unwrap()], "设计");
        assert!(excerpt(&format!("{}目标", "周".repeat(1000)), "目标").starts_with('…'));
        assert!(!Filter::Open.task(true));
        assert!(Filter::Done.task(true));
        assert!(!Filter::Memos.task(false));
    }
}
