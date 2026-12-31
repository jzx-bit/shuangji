use super::*;
use crate::store::{self, DONE, OPEN, PENDING, StageEdit};

pub(super) struct Settings {
    pub project: i64,
    before: Vec<String>,
    edits: Vec<StageEdit>,
    new_name: String,
    focus: bool,
    pub error: Option<String>,
}

impl Settings {
    pub fn new(project: &Project) -> Self {
        Self {
            project: project.id,
            before: project.stages.clone(),
            edits: project
                .stages
                .iter()
                .map(|name| StageEdit {
                    original: Some(name.clone()),
                    name: name.clone(),
                })
                .collect(),
            new_name: String::new(),
            focus: true,
            error: None,
        }
    }
    fn add(&mut self, name: String) {
        self.edits.push(StageEdit {
            original: None,
            name,
        });
        self.focus = true;
    }

    fn row(&mut self, ui: &mut Ui, i: usize) -> Option<Command> {
        let mut action = None;
        ui.horizontal(|ui| {
            dot(ui, stage_color(i));
            ui.add(
                TextEdit::singleline(&mut self.edits[i].name)
                    .char_limit(20)
                    .desired_width(248.)
                    .margin(Margin::symmetric(7, 5)),
            );
            for (label, hint, enabled, cmd) in [
                ("↑", "上移", i > 0, Command::Up),
                ("↓", "下移", i + 1 < self.edits.len(), Command::Down),
                ("移除", "保存后移除状态", true, Command::Remove),
            ] {
                if ui
                    .add_enabled(enabled, Button::new(label).small())
                    .on_hover_text(hint)
                    .clicked()
                {
                    action = Some(cmd);
                }
            }
        });
        action
    }
}

enum Command {
    Up,
    Down,
    Remove,
}

pub(super) fn stage_color(i: usize) -> Color32 {
    let colors = palette().project_colors;
    colors[i % colors.len()]
}

fn dot(ui: &mut Ui, color: Color32) {
    let (r, _) = ui.allocate_exact_size(vec2(14., 20.), Sense::hover());
    ui.painter().circle_filled(r.center(), 4., color);
}

fn fixed(ui: &mut Ui, title: &str) {
    ui.horizontal(|ui| {
        dot(
            ui,
            if title == DONE {
                palette().accent
            } else {
                palette().muted
            },
        );
        ui.label(title);
        field_label(ui, "固定");
    });
}

pub(super) fn choices(project: &Project) -> impl Iterator<Item = &str> {
    std::iter::once(PENDING)
        .chain(project.stages.iter().map(String::as_str))
        .chain([DONE])
}

pub(super) fn matches_filter(
    view: View,
    filter: Option<&str>,
    task: &Task,
    today: &str,
    end: &str,
) -> bool {
    if let (View::Project(id), Some(name)) = (view, filter) {
        return task.fields.project_id == id && task.status() == name;
    }
    view.matches(task, today, end)
}

impl PlanApp {
    pub(super) fn stage_filters(&mut self, ui: &mut Ui, id: i64) {
        let project = self
            .snapshot
            .projects
            .iter()
            .find(|p| p.id == id)
            .expect("selected project");
        let mut selection = None;
        let mut board = self.board;
        let viewport = ui.available_width();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.;
            if style::segment(ui, Icon::Tasks, "列表", !board) {
                board = false;
            }
            if style::segment(ui, Icon::Board, "看板", board) {
                board = true;
            }
            if board {
                board::column_controls(ui, project, viewport);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(
                        !self.busy,
                        Button::new(RichText::new("状态设置").color(palette().accent))
                            .frame(false)
                            .small(),
                    )
                    .clicked()
                {
                    self.stage_editor = Some(Settings::new(project));
                }
            });
        });
        if self.board != board {
            self.toggle_board(ui.ctx());
            return;
        }
        if self.board {
            ui.add_space(4.);
            return;
        }
        egui::ScrollArea::vertical()
            .id_salt(("stage_filters", id))
            .max_height(104.)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().button_padding = vec2(9., 7.);
                    ui.spacing_mut().item_spacing = vec2(6., 5.);
                    for (n, name) in std::iter::once(OPEN).chain(choices(project)).enumerate() {
                        let count = if n == 0 {
                            project.open_count
                        } else {
                            self.status_counts.get(name).copied().unwrap_or(0)
                        };
                        let active = self.stage_filter.as_deref().unwrap_or(OPEN) == name;
                        let color = if active {
                            palette().accent
                        } else {
                            palette().muted
                        };
                        let button = ui.selectable_label(
                            active,
                            RichText::new(format!("{name}  {count}"))
                                .size(12.5)
                                .color(color),
                        );
                        let button = button.on_hover_text(match name {
                            OPEN => "显示待完成和所有中间状态的任务".to_owned(),
                            PENDING => "仅显示尚未进入中间状态的待办".to_owned(),
                            DONE => "显示已完成的任务，拖到这里即可完成".to_owned(),
                            _ => format!("筛选「{name}」，也可拖入任务修改状态"),
                        });
                        if button.clicked() && !active {
                            selection = Some((n > 0).then(|| name.to_owned()));
                        }
                        if n > 0 {
                            drag::target(
                                ui,
                                button.rect,
                                Destination::Stage(project.id, name.to_owned()),
                            );
                        }
                    }
                });
            });
        ui.add_space(8.);
        if let Some(filter) = selection {
            self.close_editor();
            self.departure = None;
            self.stage_filter = filter;
            self.refresh_rows();
            ui.ctx().request_repaint();
        }
    }

    pub(super) fn stage_dialog(&mut self, ctx: &Context) {
        let Some(settings) = &mut self.stage_editor else {
            return;
        };
        let project = self
            .snapshot
            .projects
            .iter()
            .find(|p| p.id == settings.project)
            .expect("configured project");
        let mut change = None;
        let mut close = false;
        let dialog = |ui: &mut Ui| {
            ui.set_width(420.);
            if self.busy {
                ui.disable();
            }
            close = style::dialog_title(ui, Icon::Board, "项目状态设置");
            ui.label(
                RichText::new(project_label(project))
                    .strong()
                    .color(palette().accent),
            );
            ui.label(
                RichText::new("中间状态仅用于此项目，统一计入待办。")
                    .color(palette().muted)
                    .size(13.),
            );
            ui.separator();
            fixed(ui, PENDING);
            let mut row_action = None;
            egui::ScrollArea::vertical()
                .id_salt("edit_stages")
                .max_height((ctx.content_rect().height() - 370.).clamp(105., 290.))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for i in 0..settings.edits.len() {
                        if let Some(action) = settings.row(ui, i) {
                            row_action = Some((i, action));
                        }
                    }
                });
            if let Some((i, cmd)) = row_action {
                match cmd {
                    Command::Up => settings.edits.swap(i - 1, i),
                    Command::Down => settings.edits.swap(i, i + 1),
                    Command::Remove => {
                        settings.edits.remove(i);
                    }
                }
                ctx.request_repaint();
            }
            ui.horizontal(|ui| {
                dot(ui, palette().border);
                let input = ui.add(
                    TextEdit::singleline(&mut settings.new_name)
                        .return_key(None)
                        .char_limit(20)
                        .hint_text(RichText::new("例如  进行中、待上线").weak())
                        .desired_width(248.)
                        .margin(Margin::symmetric(7, 5)),
                );
                if std::mem::take(&mut settings.focus) {
                    input.request_focus();
                }
                let can = !settings.new_name.trim().is_empty();
                if ui.add_enabled(can, Button::new("＋ 添加")).clicked()
                    || !self.busy
                        && can
                        && input.has_focus()
                        && ui.input(|i| self.ime.plain_enter(&i.events))
                {
                    let name = std::mem::take(&mut settings.new_name);
                    settings.add(name.trim().to_owned());
                    ctx.request_repaint();
                }
            });
            fixed(ui, DONE);
            ui.separator();
            if settings.edits.is_empty() && settings.new_name.trim().is_empty() {
                ui.horizontal(|ui| {
                    field_label(ui, "快速填入");
                    for (label, names) in [
                        ("开发项目", ["进行中", "开发完成", "待上线"]),
                        ("日常计划", ["准备中", "处理中", "等待反馈"]),
                    ] {
                        if ui.small_button(label).clicked() {
                            for name in names {
                                settings.add(name.to_owned());
                            }
                        }
                    }
                });
            }
            let mut edits = settings.edits.clone();
            if !settings.new_name.trim().is_empty() {
                edits.push(StageEdit {
                    original: None,
                    name: settings.new_name.clone(),
                });
            }
            for e in &mut edits {
                e.name = e.name.trim().to_owned();
            }
            let error = store::validate_stages(edits.iter().map(|e| e.name.as_str())).err();
            let removed = settings
                .before
                .iter()
                .filter(|name| !edits.iter().any(|e| e.original.as_ref() == Some(*name)))
                .collect::<Vec<_>>();
            let mut reset = std::collections::HashSet::new();
            if !removed.is_empty() {
                reset.extend(
                    self.snapshot
                        .tasks
                        .iter()
                        .filter(|t| {
                            t.fields.project_id == project.id
                                && t.fields
                                    .stage
                                    .as_ref()
                                    .is_some_and(|name| removed.contains(&name))
                        })
                        .map(|t| t.id),
                );
            }
            if !reset.is_empty() {
                ui.colored_label(
                    palette().amber,
                    format!(
                        "将清除 {} 项任务的中间状态。待办回到「待完成」，完成记录不变。",
                        reset.len()
                    ),
                );
            }
            if let Some(error) = &error {
                ui.colored_label(palette().danger, error.to_string());
            }
            if let Some(error) = &settings.error {
                ui.colored_label(palette().danger, error);
            }
            let changed = edits.len() != settings.before.len()
                || edits
                    .iter()
                    .zip(&settings.before)
                    .any(|(e, old)| e.original.as_ref() != Some(old) || e.name != *old);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(
                        changed && error.is_none(),
                        primary_button(if !reset.is_empty() {
                            "保存并重置状态"
                        } else {
                            "保存设置"
                        }),
                    )
                    .clicked()
                {
                    settings.error = None;
                    change = Some(Change::ConfigureStages(
                        project.id,
                        settings.before.clone(),
                        edits,
                        reset,
                    ));
                }
                if ui.button("取消").clicked() {
                    close = true;
                }
            });
        };
        let modal = egui::Modal::new(egui::Id::new("stage_settings"))
            .frame(card().inner_margin(Margin::same(20)))
            .backdrop_color(Color32::from_black_alpha(68))
            .show(ctx, dialog);
        if (close || modal.should_close()) && !self.busy {
            self.stage_editor = None;
        } else if let Some(change) = change {
            self.submit(change);
        }
    }
}

pub(super) fn stage_rect(row: Rect, task: &Task, project: &Project) -> Option<Rect> {
    if project.stages.is_empty() || row.width() < 396. {
        return None;
    }
    let width = (task.status().chars().count() as f32 * 12. + 20.).clamp(55., 85.);
    let right = due_rect(row, task).left() - 6.;
    Some(Rect::from_center_size(
        pos2(right - width / 2., row.center().y),
        vec2(width, 26.),
    ))
}

pub(super) fn paint_stage(painter: &egui::Painter, area: Rect, project: &Project, task: &Task) {
    let ink = if task.completed() {
        palette().accent
    } else if let Some(i) = project.stages.iter().position(|s| s == task.status()) {
        stage_color(i)
    } else {
        palette().muted
    };
    painter.rect_filled(area, 8, ink.gamma_multiply(0.095));
    style::paint_line(painter, area.shrink2(vec2(8., 0.)), task.status(), 12., ink);
}

pub(super) fn choose(
    ui: &mut Ui,
    project: &Project,
    selected: Option<&str>,
) -> Option<Destination> {
    let mut result = None;
    for name in choices(project) {
        if ui.selectable_label(selected == Some(name), name).clicked() {
            result = Some(Destination::Stage(project.id, name.to_owned()));
            ui.close();
        }
    }
    result
}
