use super::*;
use chrono::Days;
use std::collections::HashSet;

#[derive(Default)]
pub(super) struct Selection {
    tasks: HashSet<i64>,
    anchor: Option<i64>,
    hidden: [bool; dashboard::GROUPS.len()],
}

impl Selection {
    pub fn len(&self) -> usize {
        self.tasks.len()
    }
    pub fn active(&self) -> bool {
        !self.tasks.is_empty()
    }
    pub fn contains(&self, id: i64) -> bool {
        self.tasks.contains(&id)
    }
    pub fn clear(&mut self) {
        self.tasks.clear();
        self.anchor = None;
    }
    pub fn set_hidden(&mut self, hidden: [bool; dashboard::GROUPS.len()]) {
        if self.hidden != hidden {
            self.hidden = hidden;
            self.clear();
        }
    }

    fn toggle(&mut self, rows: &[i64], id: i64, range: bool) {
        if !rows.contains(&id) {
            return;
        }
        if range
            && let Some(anchor) = self.anchor
            && let Some(a) = rows.iter().position(|&item| item == anchor)
            && let Some(b) = rows.iter().position(|&item| item == id)
        {
            self.tasks.extend(&rows[a.min(b)..=a.max(b)]);
        } else {
            if !self.tasks.insert(id) {
                self.tasks.remove(&id);
            }
            self.anchor = Some(id);
        }
    }
}

pub(super) fn quick_dates(today: NaiveDate) -> [(&'static str, NaiveDate); 4] {
    let day = today.weekday().num_days_from_monday() as u64;
    [
        ("今天", today),
        ("明天", today + Days::new(1)),
        ("本周末", today + Days::new(5u64.saturating_sub(day))),
        ("下周一", today + Days::new(7 - day)),
    ]
}

impl PlanApp {
    fn expanded_rows(&self) -> impl DoubleEndedIterator<Item = usize> + '_ {
        self.visible_rows.iter().copied().filter(|&i| {
            let group = dashboard::group(&self.snapshot.tasks[i], &self.today, &self.last_day);
            !self.selection.hidden[group]
        })
    }

    pub(super) fn list_keys(&mut self, ctx: &Context) {
        if self.busy
            || ctx.wants_keyboard_input()
            || self.ime.composing_this_frame()
            || egui::Popup::is_any_open(ctx)
        {
            return;
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::A)) {
            self.select_all_visible();
            return;
        }
        if self.selection.active() || self.editor.as_ref().is_some_and(|d| d.original.is_none()) {
            return;
        }
        let key = ctx.input_mut(|input| {
            [Key::ArrowDown, Key::ArrowUp, Key::Space]
                .into_iter()
                .find(|key| input.consume_key(egui::Modifiers::NONE, *key))
        });
        let Some(key) = key else { return };
        let current = self.edited_task_id();
        let matches = |&i: &usize| Some(self.snapshot.tasks[i].id) == current;
        if key == Key::Space {
            let position = self.expanded_rows().find(matches);
            if let Some(i) = position {
                if self.has_unsaved(self.snapshot.tasks[i].id) {
                    self.motion.notify("请先保存这项任务的草稿".into(), None);
                } else {
                    self.perform_action(ctx, Some(RowAction::Toggle(i)));
                }
            }
            return;
        }
        let next = {
            let mut rows = self.expanded_rows();
            if key == Key::ArrowDown {
                if current.is_some() {
                    rows.find(matches);
                }
                rows.next()
            } else {
                if current.is_some() {
                    rows.rfind(matches);
                }
                rows.next_back()
            }
        };
        if let Some(i) = next {
            self.locate = Some(self.snapshot.tasks[i].id);
            self.open_editor(ctx, i);
        }
    }

    fn expanded_ids(&self) -> Vec<i64> {
        self.expanded_rows()
            .map(|i| self.snapshot.tasks[i].id)
            .collect()
    }

    pub(super) fn select_rows(&mut self, id: i64, range: bool) {
        if !self.selection.active() {
            self.selection.anchor = self.edited_task_id();
        }
        self.close_editor();
        let rows = self.expanded_ids();
        self.selection.toggle(&rows, id, range);
    }

    pub(super) fn select_all_visible(&mut self) {
        self.close_editor();
        let rows = self.expanded_ids();
        self.selection.anchor = rows.first().copied();
        self.selection.tasks = rows.into_iter().collect();
    }

    pub(super) fn selected_tasks(&self) -> impl Iterator<Item = &Task> {
        self.snapshot
            .tasks
            .iter()
            .filter(|t| self.selection.contains(t.id))
    }

    pub(super) fn complete_selection(&self) -> bool {
        self.selected_tasks().any(|t| !t.completed())
    }

    pub(super) fn selection_bar(&mut self, ui: &mut Ui) {
        let count = self.selection.tasks.len();
        let mut dest = None;
        Frame::new()
            .fill(palette().selected)
            .corner_radius(9)
            .inner_margin(Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().button_padding = vec2(6., 5.);
                    ui.spacing_mut().item_spacing.x = 5.;
                    ui.label(
                        RichText::new(format!("已选 {count} 项"))
                            .strong()
                            .color(palette().accent),
                    );
                    ui.separator();
                    ui.menu_button("日期", |ui| {
                        dest = date_choices(ui);
                        if ui.button("清除截止日期").clicked() {
                            dest = Some(Destination::NoDate);
                            ui.close();
                        }
                    });
                    ui.menu_button("项目", |ui| {
                        for project in &self.snapshot.projects {
                            if ui.button(project_label(project)).clicked() {
                                dest = Some(Destination::Project(project.id));
                                ui.close();
                            }
                        }
                    });
                    ui.menu_button("优先级", |ui| {
                        for n in 1..=4 {
                            if ui.button(priority_name(n)).clicked() {
                                dest = Some(Destination::Priority(n));
                                ui.close();
                            }
                        }
                    });
                    if let View::Project(id) = self.view {
                        let project = self
                            .snapshot
                            .projects
                            .iter()
                            .find(|p| p.id == id)
                            .expect("selected project");
                        if !project.stages.is_empty() || self.board {
                            ui.menu_button("状态", |ui| {
                                dest = stages::choose(ui, project, None);
                            });
                        }
                    }
                    let complete = self.complete_selection();
                    if ui.button(if complete { "完成" } else { "恢复" }).clicked() {
                        dest = Some(Destination::Complete(complete));
                    }
                    if icon_button(ui, Icon::Close, "取消多选 · Esc").clicked() {
                        self.selection.clear();
                    }
                });
            });
        if let Some(dest) = dest
            && !self.busy
        {
            let changes = self.selected_changes(&dest);
            let message = format!("已更新 {} 项任务", changes.len());
            self.apply_actions(changes, message);
        }
    }

    pub(super) fn selected_changes(
        &self,
        dest: &Destination,
    ) -> Vec<(i64, crate::store::TaskPatch)> {
        let today = Local::now().date_naive();
        self.selected_tasks()
            .filter_map(|task| {
                drag::patch_for(task, dest, today, &self.snapshot.projects)
                    .map(|(patch, _)| (task.id, patch))
            })
            .collect()
    }
}

pub(super) fn date_choices(ui: &mut Ui) -> Option<Destination> {
    for (label, day) in quick_dates(Local::now().date_naive()) {
        if ui
            .button(format!("{label}   {}", day.format("%m/%d")))
            .clicked()
        {
            ui.close();
            return Some(Destination::Date(day));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn range_selection_follows_visible_order() {
        let mut s = Selection::default();
        let rows = [12, 8, 21, 11];
        s.toggle(&rows, 99, false);
        assert!(!s.active());
        s.toggle(&rows, 21, false);
        s.toggle(&rows, 12, true);
        assert_eq!(s.tasks, HashSet::from([12, 8, 21]));
        s.toggle(&rows, 8, false);
        assert_eq!(s.tasks, HashSet::from([12, 21]));
        s.set_hidden([true; 7]);
        assert!(!s.active());
    }
}
