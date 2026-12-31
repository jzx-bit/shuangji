use super::*;
use crate::store::{DONE, PENDING};

const CARD: f32 = 122.;
const GAP: f32 = 11.;
const MIN_WIDTH: f32 = 220.;

pub(super) fn column_controls(ui: &mut Ui, project: &Project, viewport: f32) {
    let cols = project.stages.len() + 2;
    let jump = MIN_WIDTH + GAP;
    let max = cols as f32 * jump - GAP - viewport;
    if max <= 0. {
        return;
    }
    let key = egui::Id::new(("board_offset", project.id));
    let offset = ui.data(|d| d.get_temp::<f32>(key)).unwrap_or(0.);
    for (label, tip, change, enabled) in [
        ("‹", "向左浏览状态", -jump, offset > 1.),
        ("›", "向右浏览状态", jump, offset < max - 1.),
    ] {
        if ui
            .add_enabled(enabled, Button::new(label).min_size(vec2(29., 29.)))
            .on_hover_text(tip)
            .clicked()
        {
            ui.data_mut(|d| d.insert_temp(key.with("goto"), (offset + change).clamp(0., max)));
        }
    }
}

// Stable status order keeps the selected list sort within each column.
pub(super) fn order(rows: &mut [usize], project: &Project, tasks: &[Task]) {
    let ranks: HashMap<_, _> = stages::choices(project)
        .enumerate()
        .map(|(i, name)| (name, i))
        .collect();
    rows.sort_by_key(|i| ranks[tasks[*i].status()]);
}

impl PlanApp {
    pub(super) fn toggle_board(&mut self, ctx: &Context) {
        self.close_editor();
        self.departure = None;
        self.board = !self.board;
        self.stage_filter = None;
        self.selection.set_hidden([false; dashboard::GROUPS.len()]);
        self.refresh_rows();
        ctx.request_repaint();
    }

    pub(super) fn project_board(&mut self, ui: &mut Ui, id: i64) -> Option<RowAction> {
        let project = self
            .snapshot
            .projects
            .iter()
            .find(|p| p.id == id)
            .expect("project board");
        let columns = project.stages.len() + 2;
        let h = (ui.available_height() - 12.).max(140.);
        let width = ((ui.available_width() + GAP) / columns as f32 - GAP).max(MIN_WIDTH);
        let locate = self.locate.take();
        let mut new_in = None;
        let mut action = None;
        let mut rows = self.visible_rows.as_slice();
        let key = egui::Id::new(("board_offset", id));
        let mut scroll = egui::ScrollArea::horizontal()
            .id_salt(("project_board", id))
            .auto_shrink([false, false]);
        if let Some(offset) = ui.data_mut(|d| d.remove_temp::<f32>(key.with("goto"))) {
            scroll = scroll.horizontal_scroll_offset(offset);
        }
        let output = scroll.show(ui, |ui| {
            if drag::dragging(ui.ctx())
                && let Some(pos) = ui.ctx().pointer_hover_pos()
            {
                let rect = ui.clip_rect();
                if rect.contains(pos) {
                    let speed = (35. - (pos.x - rect.left())).max(0.)
                        - (35. - (rect.right() - pos.x)).max(0.);
                    if speed != 0. {
                        let delta = speed * ui.input(|i| i.stable_dt.min(0.04)) * 18.;
                        ui.scroll_with_delta_animation(
                            vec2(delta, 0.),
                            egui::style::ScrollAnimation::none(),
                        );
                        ui.ctx().request_repaint();
                    }
                }
            }
            ui.spacing_mut().item_spacing.x = GAP;
            ui.horizontal_top(|ui| {
                for (col, name) in stages::choices(project).enumerate() {
                    let size = rows
                        .iter()
                        .take_while(|&&i| self.snapshot.tasks[i].status() == name)
                        .count();
                    let (members, rest) = rows.split_at(size);
                    rows = rest;
                    let (r, _) = ui.allocate_exact_size(vec2(width, h), Sense::hover());
                    let reveal = locate.and_then(|id| {
                        members
                            .iter()
                            .position(|&i| self.snapshot.tasks[i].id == id)
                    });
                    if reveal.is_some() {
                        ui.scroll_to_rect(r, None);
                    }
                    if !ui.is_rect_visible(r) {
                        continue;
                    }
                    let p = palette();
                    let tone = match name {
                        DONE => p.accent,
                        PENDING => p.muted,
                        _ => stages::stage_color(col - 1),
                    };
                    ui.painter()
                        .rect_filled(r, 14, p.nav.lerp_to_gamma(tone, 0.035));
                    let left = r.left_top() + vec2(17., 25.);
                    ui.painter().circle_filled(left, 4.5, tone);
                    let title =
                        Rect::from_min_size(left + vec2(13., -13.), vec2(width - 103., 26.));
                    let clipped = style::bold_line(ui.painter(), title, name, 14.5, p.ink);
                    if clipped {
                        ui.interact(title, ui.id().with((col, "status_label")), Sense::hover())
                            .on_hover_text(name);
                    }
                    let count =
                        Rect::from_center_size(r.right_top() + vec2(-51., 25.), vec2(28., 23.));
                    ui.painter().rect_filled(count, 7, p.surface);
                    ui.painter().text(
                        count.center(),
                        Align2::CENTER_CENTER,
                        size,
                        style::heading_font(12.5),
                        tone,
                    );
                    if name != DONE {
                        let button =
                            Rect::from_center_size(r.right_top() + vec2(-20., 25.), vec2(29., 29.));
                        let can_add = !self.busy
                            && self.new_draft.is_none()
                            && !self
                                .editor
                                .as_ref()
                                .is_some_and(|e| e.original.is_none() && e.dirty);
                        let add =
                            ui.interact(button, ui.id().with((id, name, "new")), Sense::click());
                        if add.hovered() {
                            ui.painter().rect_filled(button, 7, p.surface);
                        }
                        style::focus_ring(ui, &add, button, 7);
                        paint_icon(
                            ui.painter(),
                            Icon::Plus,
                            button.center(),
                            if can_add { tone } else { p.control },
                        );
                        add.widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::WidgetType::Button,
                                can_add,
                                format!("在{name}中新建"),
                            )
                        });
                        if add
                            .on_hover_text(if can_add {
                                "在此列新建任务"
                            } else {
                                "请先保存草稿"
                            })
                            .clicked()
                            && can_add
                        {
                            new_in = Some((name != PENDING).then(|| name.to_owned()));
                        }
                    }
                    let body = Rect::from_min_max(r.min + vec2(9., 49.), r.max - vec2(9., 7.));
                    {
                        let ui = &mut ui.new_child(
                            egui::UiBuilder::new()
                                .id_salt(("column", id, name))
                                .max_rect(body)
                                .layout(Layout::top_down(Align::Min)),
                        );
                        ui.set_clip_rect(ui.clip_rect().intersect(body));
                        ui.spacing_mut().item_spacing.y = GAP;
                        if members.is_empty() {
                            let msg = if self.search.trim().is_empty() {
                                "拖动任务到这里"
                            } else {
                                "没有匹配的任务"
                            };
                            let slot = Rect::from_min_size(body.min, vec2(body.width(), 72.));
                            ui.painter().rect_stroke(
                                slot,
                                10,
                                Stroke::new(1., p.border),
                                egui::StrokeKind::Inside,
                            );
                            ui.painter().text(
                                slot.center(),
                                Align2::CENTER_CENTER,
                                msg,
                                FontId::proportional(12.5),
                                p.muted,
                            );
                        } else {
                            let mut scroll = egui::ScrollArea::vertical()
                                .id_salt("cards")
                                .auto_shrink([false, false]);
                            if let Some(at) = reveal {
                                scroll = scroll.vertical_scroll_offset(
                                    ((CARD + GAP) * at as f32 - (body.height() - CARD) * 0.5)
                                        .max(0.),
                                );
                            }
                            scroll.show_rows(ui, CARD, size, |ui, range| {
                                drag::scroll(ui);
                                for &i in &members[range] {
                                    if let Some(a) = self.board_card(ui, i, project) {
                                        action = Some(a);
                                    }
                                }
                            });
                        }
                    }
                    if drag::dragging(ui.ctx()) {
                        drag::target(ui, r, Destination::Stage(id, name.to_owned()));
                    }
                }
            });
        });
        ui.data_mut(|d| d.insert_temp(key, output.state.offset.x));
        if let Some(stage) = new_in {
            self.new_task(ui.ctx());
            let draft = self.editor.as_mut().expect("column draft");
            draft.fields.stage = stage;
        }
        action
    }

    fn board_card(&self, ui: &mut Ui, i: usize, project: &Project) -> Option<RowAction> {
        let t = &self.snapshot.tasks[i];
        let p = palette();
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), CARD), Sense::hover());
        let response = ui
            .interact(r, ui.id().with(("card", t.id)), Sense::click_and_drag())
            .on_hover_cursor(egui::CursorIcon::Grab);
        let batch = self.selection.active();
        let active = self.selection.contains(t.id) || self.edited_task_id() == Some(t.id);
        let lifted = drag::lifted(ui.ctx(), t.id) || batch && active && drag::dragging(ui.ctx());
        let hover = style::transition(
            ui.ctx(),
            response.id.with("hover"),
            response.hovered() && !lifted,
        );
        let flash = drag::landing(ui.ctx(), t.id).unwrap_or(0.);
        let mut painter = ui.painter().clone();
        if lifted {
            painter.set_opacity(0.32);
        }
        let fill = if active {
            p.selected
        } else {
            p.surface.lerp_to_gamma(p.selected, flash)
        };
        let border = if active {
            p.accent
        } else {
            p.border.lerp_to_gamma(p.accent, hover * 0.62)
        };
        painter.rect(
            r,
            11,
            fill,
            Stroke::new(1., border),
            egui::StrokeKind::Inside,
        );
        style::focus_ring(ui, &response, r, 11);
        let check = Rect::from_center_size(r.min + vec2(21., 23.), vec2(30., 34.));
        let toggle = ui.interact(check, response.id.with("check"), Sense::click());
        style::focus_ring(ui, &toggle, check, 7);
        toggle.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::Checkbox,
                !self.busy,
                if batch { active } else { t.completed() },
                &t.fields.title,
            )
        });
        if batch {
            if active {
                painter.circle_filled(check.center(), 10., p.accent);
                draw_check(&painter, check.center(), p.on_accent, 0.78);
            } else {
                painter.circle_stroke(check.center(), 9., Stroke::new(1.5, p.control));
            }
        } else {
            paint_check(&painter, t, check.center(), toggle.hovered());
        }
        let more = Rect::from_center_size(r.right_top() + vec2(-18., 23.), vec2(27., 30.));
        let options = ui.interact(more, response.id.with("more"), Sense::click());
        if !batch {
            painter.text(
                more.center(),
                Align2::CENTER_CENTER,
                "···",
                FontId::proportional(17.),
                p.muted,
            );
            style::focus_ring(ui, &options, more, 7);
            options.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::WidgetType::Button,
                    !self.busy,
                    "更改任务状态及日期",
                )
            });
            if !self.busy {
                egui::Popup::menu(&options).show(|ui| drag::row_options(ui, t, project, [None; 2]));
                response.context_menu(|ui| drag::row_options(ui, t, project, [None; 2]));
            }
        }
        let full = t.fields.title.as_str();
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, !self.busy, active, full)
        });
        let mark = r.left_bottom() + vec2(20., -23.);
        let hit = Rect::from_min_size(mark - vec2(12., 16.), vec2(124., 32.));
        let when = ui.interact(hit, response.id.with("date"), Sense::click());
        style::focus_ring(ui, &when, hit, 7);
        if !self.busy && !batch {
            drag::date_menu(&when, t);
        }
        when.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                !self.busy,
                format!("调整日期 {}", t.due_day().unwrap_or("无日期")),
            )
        });
        let clipped = self.paint_board_content(&painter, r, t, when.hovered());
        if !self.busy && (!batch || active) {
            drag::list_source(&response, t, r, batch);
        }
        let action = if self.busy {
            None
        } else if toggle.clicked() {
            Some(RowAction::Toggle(i))
        } else if response.clicked() || batch && (options.clicked() || when.clicked()) {
            Some(RowAction::Open(i))
        } else {
            None
        };
        if clipped {
            response.on_hover_text(full);
        }
        action
    }

    pub(super) fn paint_board_content(
        &self,
        painter: &egui::Painter,
        r: Rect,
        t: &Task,
        date_hover: bool,
    ) -> bool {
        let p = palette();
        let title = Rect::from_min_max(r.min + vec2(37., 8.), r.right_top() + vec2(-30., 38.));
        let full = t.fields.title.as_str();
        let clipped = style::paint_line(
            painter,
            title,
            full,
            14.5,
            if t.completed() { p.muted } else { p.ink },
        );
        let mut meta = rich::snippet(&t.fields.notes);
        if meta.is_empty() {
            meta = t
                .fields
                .labels
                .iter()
                .map(|l| format!("#{l}"))
                .collect::<Vec<_>>()
                .join("  ");
        }
        if self.has_unsaved(t.id) {
            meta = format!("有草稿  {meta}");
        }
        let note = Rect::from_min_max(r.min + vec2(13., 39.), r.right_top() + vec2(-13., 65.));
        style::paint_line(painter, note, &meta, 12.5, p.muted);
        painter.hline(
            r.left() + 12. ..=r.right() - 12.,
            r.bottom() - 46.,
            Stroke::new(1., p.border),
        );
        let mark = r.left_bottom() + vec2(20., -23.);
        let overdue = !t.completed() && t.due_day().is_some_and(|d| d < self.today.as_str());
        let ink = if overdue { p.danger } else { p.muted };
        let date = match t.due_day() {
            None => "无日期".to_owned(),
            Some(day) if day == self.today => "今天".to_owned(),
            Some(day) => day[5..].replace('-', "/"),
        };
        let time = t
            .fields
            .due
            .as_deref()
            .and_then(|d| d.get(11..16))
            .unwrap_or("");
        paint_icon(painter, Icon::Clock, mark, ink);
        painter.text(
            mark + vec2(15., 0.),
            Align2::LEFT_CENTER,
            format!("{date} {time}"),
            FontId::proportional(12.5),
            if date_hover { p.accent } else { ink },
        );
        if t.fields.pinned {
            paint_icon(
                painter,
                Icon::Pin,
                r.right_bottom() - vec2(20., 23.),
                p.amber,
            );
        }

        clipped
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_keep_list_order_and_completed_tasks_use_the_final_column() {
        let project = Project {
            id: 2,
            name: "设计".into(),
            stages: vec!["进行中".into(), "待反馈".into()],
            open_count: 4,
            task_count: 5,
        };
        let task = |id, stage: Option<&str>, done: bool| Task {
            id,
            fields: TaskFields {
                project_id: 2,
                stage: stage.map(str::to_owned),
                ..Default::default()
            },
            revision: 1,
            created_at: String::new(),
            updated_at: String::new(),
            completed_at: done.then(|| "2026-12-01T10:00:00Z".to_owned()),
        };
        let tasks = [
            task(1, None, false),
            task(2, Some("进行中"), true),
            task(3, Some("待反馈"), false),
            task(4, Some("进行中"), false),
            task(5, Some("进行中"), false),
        ];
        let mut rows = [4, 1, 2, 3, 0];
        order(&mut rows, &project, &tasks);
        assert_eq!(rows, [0, 4, 3, 2, 1]);
        let mut filtered = [2, 4, 1];
        order(&mut filtered, &project, &tasks);
        assert_eq!(filtered, [4, 2, 1]);
    }
}
