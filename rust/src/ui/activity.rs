use super::*;
use crate::activity::{self as data, Command, Habit, Timer, open};
use chrono::Days;
use rusqlite::Connection;
use std::{path::Path, time::Duration};

#[derive(Default)]
struct Stats {
    sessions: Vec<(String, String, u64)>,
    today: (usize, u64),
    total: (usize, u64),
    habits: Vec<Habit>,
}

impl Stats {
    fn read(db: &Connection, today: NaiveDate) -> anyhow::Result<Self> {
        let mut stats = Stats::default();
        let mut totals = db.prepare(
            "SELECT count(*),coalesce(sum(seconds),0) FROM sessions WHERE finished LIKE ?1",
        )?;
        let pair = |row: &rusqlite::Row<'_>| Ok((row.get(0)?, row.get(1)?));
        stats.today = totals.query_row([format!("{today}%")], pair)?;
        stats.total = totals.query_row(["%"], pair)?;
        stats.sessions = db
            .prepare("SELECT finished,title,seconds FROM sessions ORDER BY rowid DESC LIMIT 50")?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        stats.habits = data::habits(db, today)?;
        Ok(stats)
    }
}

#[derive(Default)]
pub(super) struct Activity {
    stats: Option<Stats>,
    day: Option<NaiveDate>,
    timer: Option<Timer>,
    edit: Option<HabitEditor>,
    minutes: u32,
    stopwatch: bool,
    topic: String,
    habit_name: String,
    habit_time: String,
    archived: bool,
    error: Option<String>,
    recorded: bool,
}

impl Activity {
    fn clock(&self) -> String {
        let elapsed = self.elapsed().as_secs();
        let seconds = if self.stopwatch {
            elapsed
        } else {
            (self.minutes as u64 * 60).saturating_sub(elapsed)
        };
        format!("{:02}:{:02}", seconds / 60, seconds % 60)
    }

    pub(super) fn rail_label(&self) -> String {
        if self.running() {
            self.clock()
        } else if self.timer.is_none() {
            "专注".into()
        } else if self.error.is_some() {
            "未记录".into()
        } else {
            "已暂停".into()
        }
    }

    pub(super) fn pending_session(&self) -> bool {
        self.timer.is_some()
    }
    fn running(&self) -> bool {
        self.timer.as_ref().is_some_and(|t| t.started_ms.is_some())
    }
    pub(super) fn editing(&self) -> bool {
        self.edit.is_some()
    }

    pub(super) fn sync(&mut self, timer: Option<Timer>) {
        if let Some(active) = &timer {
            self.minutes = if active.minutes > 0 {
                active.minutes
            } else {
                25
            };
            self.stopwatch = active.minutes == 0;
            self.topic = active.title.clone();
            self.recorded = false;
        } else if let Some(previous) = &self.timer {
            self.recorded = previous
                .deadline()
                .is_some_and(|d| d <= Local::now().timestamp_millis());
        }
        self.timer = timer;
        self.refresh();
    }

    fn apply(&mut self, database: &Path, cmd: Command<'_>) -> bool {
        let result = open(database).and_then(|mut db| {
            data::control(
                &mut db,
                cmd,
                self.timer.as_ref().map(Timer::version),
                Local::now(),
            )
        });
        match result {
            Ok(timer) => {
                self.sync(timer);
                true
            }
            Err(e) => {
                self.error = Some(e.to_string());
                false
            }
        }
    }
    pub(super) fn start_task(&mut self, database: &Path, title: &str) -> bool {
        if self.pending_session() {
            return false;
        }
        let minutes = if self.stopwatch {
            0
        } else if self.minutes == 0 {
            25
        } else {
            self.minutes
        };
        self.apply(database, Command::Start { title, minutes })
    }
    pub(super) fn refresh(&mut self) {
        self.stats = None;
    }
    fn elapsed(&self) -> Duration {
        Duration::from_millis(
            self.timer
                .as_ref()
                .map_or(0, |t| t.elapsed(Local::now().timestamp_millis())) as u64,
        )
    }
    pub(super) fn tick(&self, ctx: &Context) {
        if self.running() {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
    }

    pub(super) fn show(
        &mut self,
        ctx: &Context,
        view: View,
        database: &Path,
        snapshot: &Snapshot,
        ime: &ImeInput,
        scene: art::Scene,
    ) {
        let today = Local::now().date_naive();
        if self.day != Some(today) {
            self.stats = None;
            self.day = Some(today);
        }
        if self.stats.is_none() && self.error.is_none() {
            match open(database).and_then(|db| Stats::read(&db, today)) {
                Ok(stats) => self.stats = Some(stats),
                Err(error) => self.error = Some(error.to_string()),
            }
        }
        if let Some(error) = self.error.clone() {
            egui::TopBottomPanel::top("activity_error").show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(palette().danger, format!("保存或读取失败 · {error}"));
                    if ui.button("重新读取").clicked() {
                        self.error = None;
                        self.stats = None;
                        ctx.request_repaint();
                    }
                });
            });
        }
        if view == View::Focus {
            self.focus(ctx, database, snapshot, scene);
        } else {
            self.habits(ctx, database, today, ime);
        }
    }

    fn history(&self, ctx: &Context) {
        let p = palette();
        egui::SidePanel::right("history")
            .exact_width((ctx.content_rect().width() * 0.27).clamp(251., 385.))
            .resizable(false)
            .frame(
                Frame::new()
                    .fill(p.panel())
                    .inner_margin(Margin::symmetric(20, 14)),
            )
            .show(ctx, |ui| {
                ui.label(style::heading("专注记录", 20.));
                ui.add_space(12.);
                let Some(stats) = &self.stats else {
                    return;
                };
                for (label, (count, seconds)) in [("今天", stats.today), ("累计", stats.total)]
                {
                    let (r, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 66.), Sense::hover());
                    ui.painter().rect_filled(r, 11, p.soft);
                    ui.painter().text(
                        r.left_center() + vec2(14., -12.),
                        Align2::LEFT_CENTER,
                        label,
                        FontId::proportional(12.5),
                        p.muted,
                    );
                    ui.painter().text(
                        r.left_center() + vec2(14., 11.),
                        Align2::LEFT_CENTER,
                        duration_label(seconds),
                        style::heading_font(17.),
                        p.ink,
                    );
                    ui.painter().text(
                        r.right_center() - vec2(14., 0.),
                        Align2::RIGHT_CENTER,
                        format!("{count} 次"),
                        style::heading_font(13.),
                        p.accent,
                    );
                }
                ui.add_space(12.);
                field_label(ui, "最近记录");
                ui.separator();
                egui::ScrollArea::vertical()
                    .id_salt("recent_sessions")
                    .show(ui, |ui| {
                        if stats.sessions.is_empty() {
                            field_label(ui, "结束并记录后，在这里回顾专注时间。");
                        }
                        for (end, title, seconds) in &stats.sessions {
                            let (r, resp) = ui.allocate_exact_size(
                                vec2(ui.available_width(), 54.),
                                Sense::hover(),
                            );
                            let mark = r.left_center() + vec2(9., 0.);
                            ui.painter()
                                .vline(mark.x, r.y_range(), Stroke::new(1., p.border));
                            ui.painter()
                                .circle(mark, 5., p.accent, Stroke::new(2., p.surface));
                            let rect = Rect::from_min_max(
                                r.min + vec2(25., 1.),
                                r.right_top() + vec2(-75., 26.),
                            );
                            if style::paint_line(
                                ui.painter(),
                                rect,
                                if title.is_empty() {
                                    "自由专注"
                                } else {
                                    title
                                },
                                14.,
                                p.ink,
                            ) {
                                resp.on_hover_text(title);
                            }
                            let stamp = end.get(..16).unwrap_or(end).replace('T', " ");
                            ui.painter().text(
                                r.left_bottom() + vec2(25., -5.),
                                Align2::LEFT_BOTTOM,
                                stamp,
                                FontId::proportional(12.),
                                p.muted,
                            );
                            ui.painter().text(
                                r.right_center(),
                                Align2::RIGHT_CENTER,
                                duration_label(*seconds),
                                FontId::proportional(13.),
                                p.accent,
                            );
                        }
                    });
            });
    }

    fn focus(&mut self, ctx: &Context, database: &Path, snapshot: &Snapshot, scene: art::Scene) {
        self.history(ctx);
        if self.minutes == 0 {
            self.minutes = 25;
        }
        egui::CentralPanel::default()
            .frame(page_frame())
            .show(ctx, |ui| {
                style::page_transition(ui, View::Focus);
                let p = palette();
                let idle = !self.pending_session();
                let elapsed = self.elapsed().as_secs();
                ui.horizontal(|ui| {
                    ui.label(style::heading("专注", 26.));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_enabled_ui(idle, |ui| {
                            ui.selectable_value(&mut self.stopwatch, true, "正计时");
                            ui.selectable_value(&mut self.stopwatch, false, "番茄计时");
                        });
                    });
                });
                ui.add_space(13.);
                let w = ui.available_width();
                let h = (w / 2.84)
                    .min(ui.available_height() * 0.49)
                    .clamp(156., 348.);
                let (r, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
                scene.paint(ui, r, 17, true);
                let plain = scene == art::Scene::Plain;
                let ink = if plain { p.ink } else { Color32::WHITE };
                let pad = (w * 0.05).clamp(22., 42.);
                let left = r.left() + pad;
                let at = pos2(left, r.center().y - 4.);
                let state = if self.running() {
                    "专注中"
                } else if idle {
                    if self.stopwatch {
                        "正计时"
                    } else {
                        "番茄计时"
                    }
                } else {
                    "已暂停"
                };
                paint_icon(ui.painter(), Icon::Clock, at + vec2(9., -h * 0.262), ink);
                ui.painter().text(
                    at + vec2(28., -h * 0.262),
                    Align2::LEFT_CENTER,
                    state,
                    style::heading_font(15.),
                    ink,
                );
                ui.painter().text(
                    at - vec2(3., 0.),
                    Align2::LEFT_CENTER,
                    self.clock(),
                    style::heading_font((h * 0.296).min(82.).min(w * 0.122)),
                    ink,
                );
                let limit = self.minutes as u64 * 60;
                let fraction = if self.stopwatch {
                    (elapsed % 60) as f32 / 60.
                } else {
                    elapsed.min(limit) as f32 / limit as f32
                };
                let topic = if self.topic.is_empty() {
                    "自由专注"
                } else {
                    self.topic.as_str()
                };
                let caption =
                    Rect::from_min_size(at + vec2(0., h * 0.225 - 11.), vec2(w * 0.45, 24.));
                if style::paint_line(ui.painter(), caption, topic, 15., ink) {
                    ui.interact(caption, ui.id().with("topic_title"), Sense::hover())
                        .on_hover_text(topic);
                }
                let track =
                    Rect::from_min_size(pos2(left, r.bottom() - h * 0.114), vec2(w - 2. * pad, 4.));
                ui.painter().rect_filled(track, 3, ink.gamma_multiply(0.32));
                if fraction > 0. {
                    ui.painter().rect_filled(
                        Rect::from_min_size(track.min, vec2(track.width() * fraction, 4.)),
                        3,
                        ink,
                    );
                }
                ui.add_space(8.);
                style::sheet()
                    .inner_margin(Margin::same(16))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let compact = ui.available_width() < 610.;
                        ui.add_enabled_ui(idle, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                field_label(ui, "关联任务");
                                let tw = if compact {
                                    ui.available_size_before_wrap().x - 12.
                                } else {
                                    (ui.available_width() - 324.).clamp(170., 485.)
                                };
                                egui::ComboBox::from_id_salt("topic")
                                    .width(tw)
                                    .truncate()
                                    .selected_text(if self.topic.is_empty() {
                                        "自由专注"
                                    } else {
                                        &self.topic
                                    })
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(
                                            &mut self.topic,
                                            String::new(),
                                            "自由专注",
                                        );
                                        for task in
                                            snapshot.tasks.iter().filter(|task| !task.completed())
                                        {
                                            ui.selectable_value(
                                                &mut self.topic,
                                                task.fields.title.clone(),
                                                &task.fields.title,
                                            );
                                        }
                                    });
                                if !self.stopwatch {
                                    if !compact {
                                        ui.add_space(9.);
                                    }
                                    field_label(ui, "时长");
                                    ui.add(
                                        egui::DragValue::new(&mut self.minutes)
                                            .range(1..=180)
                                            .suffix(" 分钟"),
                                    )
                                    .on_hover_text("单击输入或拖动调整时长");
                                    for n in [25, 40, 50] {
                                        ui.selectable_value(&mut self.minutes, n, n.to_string());
                                    }
                                }
                            });
                        });
                        ui.add_space(6.);
                        ui.horizontal_wrapped(|ui| {
                            let label = if self.running() {
                                "暂停专注"
                            } else if idle {
                                "开始专注"
                            } else {
                                "继续专注"
                            };
                            if ui
                                .add(primary_button(label).min_size(vec2(118., 40.)))
                                .clicked()
                            {
                                if idle {
                                    self.start_task(database, &self.topic.clone());
                                } else {
                                    self.apply(
                                        database,
                                        if self.running() {
                                            Command::Pause
                                        } else {
                                            Command::Resume
                                        },
                                    );
                                }
                                ctx.request_repaint();
                            }
                            if !idle
                                && ui
                                    .add_enabled(
                                        elapsed > 0,
                                        Button::new("结束并记录").min_size(vec2(112., 40.)),
                                    )
                                    .clicked()
                            {
                                self.recorded = self.apply(database, Command::Finish);
                                ctx.request_repaint();
                            }
                            if self.recorded {
                                ui.colored_label(p.accent, "本次专注已记录");
                            }
                        });
                    });
                if ui.available_height() > 83. {
                    ui.add_space(12.);
                    ui.label(style::heading("今日待办", 17.));
                    ui.add_space(2.);
                    let today = self.day.expect("activity date").to_string();
                    egui::ScrollArea::vertical()
                        .id_salt("focus_tasks")
                        .show(ui, |ui| {
                            let mut empty = true;
                            for task in snapshot.tasks.iter().filter(|t| {
                                !t.completed() && t.due_day().is_some_and(|d| d <= today.as_str())
                            }) {
                                empty = false;
                                let (rect, button) = ui.allocate_exact_size(
                                    vec2(ui.available_width(), 49.),
                                    if idle { Sense::click() } else { Sense::hover() },
                                );
                                let hover = style::transition(
                                    ctx,
                                    button.id.with("hover"),
                                    idle && button.hovered(),
                                );
                                ui.painter().rect_filled(
                                    rect,
                                    10,
                                    p.surface.lerp_to_gamma(p.selected, hover),
                                );
                                style::focus_ring(ui, &button, rect, 10);
                                ui.painter().circle_filled(
                                    rect.left_center() + vec2(17., 0.),
                                    4.,
                                    style::project_color(task.fields.project_id),
                                );
                                text_line(
                                    ui,
                                    Rect::from_min_max(
                                        rect.min + vec2(32., 0.),
                                        rect.max - vec2(46., 0.),
                                    ),
                                    &task.fields.title,
                                    14.,
                                    p.ink,
                                );
                                if idle {
                                    button.widget_info(|| {
                                        egui::WidgetInfo::labeled(
                                            egui::WidgetType::Button,
                                            true,
                                            format!("开始专注 {}", task.fields.title),
                                        )
                                    });
                                    let button = button
                                        .on_hover_text(format!("开始专注 · {}", task.fields.title))
                                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                                    paint_icon(
                                        ui.painter(),
                                        Icon::Arrow,
                                        rect.right_center() - vec2(23. - 4. * hover, 0.),
                                        p.muted.lerp_to_gamma(p.accent, hover),
                                    );
                                    if button.clicked() {
                                        self.start_task(database, &task.fields.title);
                                        ctx.request_repaint();
                                    }
                                }
                            }
                            if empty {
                                field_label(ui, "今天的待办已清空，也可以自由专注。");
                            }
                        });
                }
            });
    }

    fn habits(&mut self, ctx: &Context, database: &Path, today: NaiveDate, ime: &ImeInput) {
        let mut changed = false;
        egui::CentralPanel::default()
            .frame(page_frame())
            .show(ctx, |ui| {
                style::page_transition(ui, View::Habits);
                page_heading(ui, "习惯", Some("近七天打卡"), |ui| {
                    ui.toggle_value(&mut self.archived, "已归档");
                });
                ui.add_space(16.);
                if !self.archived {
                    ui.horizontal(|ui| {
                        let input = ui.add(
                            TextEdit::singleline(&mut self.habit_name)
                                .return_key(None)
                                .char_limit(100)
                                .hint_text(RichText::new("输入习惯名称").weak())
                                .margin(Margin::same(10))
                                .desired_width(ui.available_width() - 235.),
                        );
                        let reminder = ui
                            .add(
                                TextEdit::singleline(&mut self.habit_time)
                                    .char_limit(5)
                                    .return_key(None)
                                    .desired_width(89.)
                                    .margin(Margin::same(10))
                                    .hint_text("提醒 HH:MM"),
                            )
                            .on_hover_text("每天的本地时间，例如 08:30。留空不提醒。");
                        let add = ui
                            .add_enabled(
                                !self.habit_name.trim().is_empty(),
                                primary_button("添加习惯"),
                            )
                            .clicked();
                        if add
                            || ((input.has_focus() || reminder.has_focus())
                                && ui.input(|i| ime.plain_enter(&i.events))
                                && !self.habit_name.trim().is_empty())
                        {
                            match open(database).and_then(|mut db| {
                                data::create(
                                    &mut db,
                                    &self.habit_name,
                                    (!self.habit_time.is_empty())
                                        .then_some(self.habit_time.as_str()),
                                )
                            }) {
                                Ok(_) => {
                                    self.habit_name.clear();
                                    self.habit_time.clear();
                                    input.request_focus();
                                    changed = true;
                                }
                                Err(error) => self.error = Some(error.to_string()),
                            }
                        }
                    });
                }
                ui.add_space(16.);
                let Some(stats) = &self.stats else { return };
                let dates: [NaiveDate; 7] =
                    std::array::from_fn(|i| today - Days::new(6 - i as u64));
                let p = palette();
                let list: Vec<_> = stats
                    .habits
                    .iter()
                    .filter(|h| h.archived == self.archived)
                    .collect();
                let total = list.len();
                if total > 0 && ui.available_height() > 354. {
                    let done: [usize; 7] = std::array::from_fn(|i| {
                        list.iter().filter(|habit| habit.checked[i]).count()
                    });
                    let (r, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 109.), Sense::hover());
                    ui.painter().rect(
                        r,
                        15,
                        p.surface,
                        Stroke::new(1., p.border),
                        egui::StrokeKind::Inside,
                    );
                    let c = r.left_center() + vec2(57., 0.);
                    let ratio = done[6] as f32 / total as f32;
                    ui.painter().circle_stroke(c, 33., Stroke::new(6., p.side));
                    let progress = if ui.style().animation_time == 0. {
                        ratio
                    } else {
                        ctx.animate_value_with_time(ui.id().with("daily_habit"), ratio, 0.2)
                    };
                    style::arc(ui.painter(), c, 33., progress, Stroke::new(6., p.accent));
                    ui.painter().text(
                        c,
                        Align2::CENTER_CENTER,
                        format!("{:.0}%", ratio * 100.),
                        style::heading_font(16.),
                        p.ink,
                    );
                    ui.painter().text(
                        c + vec2(60., -13.),
                        Align2::LEFT_CENTER,
                        format!("今日打卡  {} / {total}", done[6]),
                        style::heading_font(17.),
                        p.ink,
                    );
                    ui.painter().text(
                        c + vec2(60., 16.),
                        Align2::LEFT_CENTER,
                        format!("近 7 天共 {} 次", done.iter().sum::<usize>()),
                        FontId::proportional(13.),
                        p.muted,
                    );
                    let chart = Rect::from_min_max(
                        pos2((r.left() + 308.).max(r.center().x), r.top() + 12.),
                        r.max - vec2(21., 11.),
                    );
                    let w = chart.width() / 7.;
                    for (i, date) in dates.iter().enumerate() {
                        let x = chart.left() + (i as f32 + 0.5) * w;
                        let bar = Rect::from_center_size(
                            pos2(x, chart.center().y - 8.),
                            vec2((w * 0.49).min(36.), 44.),
                        );
                        let active = Rect::from_min_max(
                            pos2(
                                bar.left(),
                                bar.bottom() - done[i] as f32 * bar.height() / total as f32,
                            ),
                            bar.max,
                        );
                        ui.painter().rect_filled(bar, 5, p.side);
                        if done[i] > 0 {
                            ui.painter().rect_filled(
                                active,
                                5,
                                if i == 6 {
                                    p.accent
                                } else {
                                    p.accent.lerp_to_gamma(p.surface, 0.45)
                                },
                            );
                        }
                        ui.painter().text(
                            pos2(x, chart.top() + 4.),
                            Align2::CENTER_CENTER,
                            done[i],
                            FontId::proportional(12.),
                            p.muted,
                        );
                        ui.painter().text(
                            pos2(x, chart.bottom() - 7.),
                            Align2::CENTER_CENTER,
                            format!(
                                "周{}",
                                calendar::WEEKDAYS[date.weekday().num_days_from_monday() as usize]
                            ),
                            FontId::proportional(12.),
                            if i == 6 { p.accent } else { p.muted },
                        );
                        ui.interact(bar, ui.id().with(("activity", i)), Sense::hover())
                            .on_hover_text(format!("{date} · 完成 {} 项", done[i]));
                    }
                    ui.add_space(14.);
                }
                let step = (ui.available_width() - 141.) / 9.5;
                let name_width = step * 2.5;
                let (header, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 45.), Sense::hover());
                ui.painter().text(
                    header.left_center() + vec2(16., 0.),
                    Align2::LEFT_CENTER,
                    if self.archived {
                        "已归档习惯"
                    } else {
                        "习惯与进度"
                    },
                    style::heading_font(14.),
                    p.muted,
                );
                let x = |i: usize| header.left() + name_width + (i as f32 + 0.5) * step;
                for (i, date) in dates.iter().enumerate() {
                    let center = pos2(x(i), header.center().y);
                    if *date == today {
                        ui.painter().rect_filled(
                            Rect::from_center_size(center, vec2(step - 4., 42.)),
                            8,
                            palette().selected,
                        );
                    }
                    let color = if *date == today {
                        palette().accent
                    } else {
                        palette().muted
                    };
                    let weekday =
                        calendar::WEEKDAYS[date.weekday().num_days_from_monday() as usize];
                    ui.painter().text(
                        center - vec2(0., 9.),
                        Align2::CENTER_CENTER,
                        format!("周{weekday}"),
                        FontId::proportional(12.),
                        color,
                    );
                    ui.painter().text(
                        center + vec2(0., 9.),
                        Align2::CENTER_CENTER,
                        date.format("%m/%d"),
                        FontId::proportional(12.),
                        color,
                    );
                }
                ui.separator();
                egui::ScrollArea::vertical().show(ui, |ui| {
                    let mut empty = true;
                    for habit in list {
                        empty = false;
                        let (row, _) =
                            ui.allocate_exact_size(vec2(ui.available_width(), 67.), Sense::hover());
                        ui.painter().rect(
                            row,
                            12,
                            p.surface,
                            Stroke::new(1., p.border),
                            egui::StrokeKind::Inside,
                        );
                        text_line(
                            ui,
                            Rect::from_min_size(
                                row.min + vec2(16., 10.),
                                vec2(name_width - 14., 25.),
                            ),
                            &habit.name,
                            15.,
                            palette().ink,
                        );
                        ui.painter().text(
                            row.min + vec2(16., 38.),
                            Align2::LEFT_TOP,
                            format!("{} / 7 天", habit.checked.iter().filter(|v| **v).count()),
                            FontId::proportional(12.),
                            palette().muted,
                        );
                        for (i, date) in dates.iter().enumerate() {
                            let center = pos2(x(i), row.center().y);
                            let checked = habit.checked[i];
                            let rect = Rect::from_center_size(center, vec2(42., 42.));
                            let response =
                                ui.interact(rect, ui.id().with((habit.id, i)), Sense::click());
                            let label = format!(
                                "{} · {} · {}",
                                habit.name,
                                date,
                                if checked { "已打卡" } else { "未打卡" }
                            );
                            response.widget_info(|| {
                                egui::WidgetInfo::selected(
                                    egui::WidgetType::Checkbox,
                                    !self.archived,
                                    checked,
                                    &label,
                                )
                            });
                            let response = response.on_hover_text(label);
                            style::focus_ring(ui, &response, rect, 12);
                            let progress = style::transition(ui.ctx(), response.id, checked);
                            let hover = !self.archived && response.hovered();
                            let radius = 14. + 2. * (std::f32::consts::PI * progress).sin();
                            let fill = if hover {
                                palette().selected
                            } else {
                                palette().canvas
                            };
                            let border = if hover {
                                palette().accent
                            } else {
                                palette().control
                            };
                            ui.painter().circle(
                                center,
                                radius,
                                fill.lerp_to_gamma(palette().accent, progress),
                                Stroke::new(1., border.lerp_to_gamma(palette().accent, progress)),
                            );
                            if progress > 0. {
                                draw_check(
                                    ui.painter(),
                                    center,
                                    palette().on_accent,
                                    0.85 * progress,
                                );
                            }
                            if !self.archived
                                && response
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .clicked()
                            {
                                match open(database).and_then(|mut db| {
                                    data::checkin(&mut db, habit.id, *date, !checked)
                                }) {
                                    Ok(_) => changed = true,
                                    Err(error) => self.error = Some(error.to_string()),
                                }
                            }
                        }
                        let settings = Rect::from_center_size(
                            row.right_center() - vec2(94., 0.),
                            vec2(78., 34.),
                        );
                        let button = ui.interact(
                            settings,
                            ui.id().with(("reminder", habit.id)),
                            Sense::click(),
                        );
                        let tip = format!("设置「{}」的名称和提醒", habit.name);
                        button.widget_info(|| {
                            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &tip)
                        });
                        let tint = if habit.reminder_time.is_some() && !self.archived {
                            p.accent
                        } else {
                            p.muted
                        };
                        let hover =
                            style::transition(ctx, button.id.with("hover"), button.hovered());
                        if hover > 0. {
                            ui.painter()
                                .rect_filled(settings, 8, p.selected.gamma_multiply(hover));
                        }
                        style::focus_ring(ui, &button, settings, 8);
                        if let Some(time) = &habit.reminder_time {
                            paint_icon(
                                ui.painter(),
                                Icon::Bell,
                                settings.left_center() + vec2(13., 0.),
                                tint,
                            );
                            ui.painter().text(
                                settings.right_center() - vec2(8., 0.),
                                Align2::RIGHT_CENTER,
                                time,
                                FontId::proportional(13.),
                                tint,
                            );
                        } else {
                            paint_icon(
                                ui.painter(),
                                Icon::Bell,
                                settings.center(),
                                tint.lerp_to_gamma(p.accent, hover),
                            );
                        }
                        if button
                            .on_hover_text(tip)
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            self.edit = Some(HabitEditor::new(habit));
                        }
                        let rect = Rect::from_center_size(
                            row.right_center() - vec2(31., 0.),
                            vec2(34., 34.),
                        );
                        let more = ui
                            .place(rect, Button::new("···").frame_when_inactive(false))
                            .on_hover_text("更多操作");
                        let mut archive = false;
                        egui::Popup::menu(&more).show(|ui| {
                            if ui.button("编辑习惯与提醒").clicked() {
                                self.edit = Some(HabitEditor::new(habit));
                                ui.close();
                            }
                            if ui
                                .button(if self.archived {
                                    "恢复习惯"
                                } else {
                                    "归档习惯"
                                })
                                .clicked()
                            {
                                archive = true;
                                ui.close();
                            }
                        });
                        if archive {
                            match open(database).and_then(|mut db| {
                                data::update(
                                    &mut db,
                                    habit.id,
                                    data::Edit {
                                        archived: Some(!self.archived),
                                        expected_revision: Some(habit.revision),
                                        ..Default::default()
                                    },
                                )
                            }) {
                                Ok(_) => changed = true,
                                Err(error) => self.error = Some(error.to_string()),
                            }
                        }
                    }
                    if empty {
                        ui.add_space(18.);
                        ui.vertical_centered(|ui| {
                            if ui.available_height() > 166. {
                                art::paper(ui, true);
                            }
                            ui.colored_label(
                                palette().muted,
                                if self.archived {
                                    "暂无归档习惯"
                                } else {
                                    "添加一个习惯，点击日期下方的圆圈打卡"
                                },
                            );
                        });
                    }
                });
            });
        if let Some(edit) = &mut self.edit
            && let Some(saved) = edit.dialog(ctx, database)
        {
            self.edit = None;
            changed |= saved;
        }
        if changed {
            self.stats = None;
            ctx.request_repaint();
        }
    }
}

struct HabitEditor {
    id: i64,
    revision: i64,
    name: String,
    remind: bool,
    time: String,
    archived: bool,
    error: Option<String>,
}

impl HabitEditor {
    fn new(h: &Habit) -> Self {
        Self {
            id: h.id,
            revision: h.revision,
            name: h.name.clone(),
            remind: h.reminder_time.is_some(),
            time: h.reminder_time.clone().unwrap_or_else(|| "20:00".into()),
            archived: h.archived,
            error: None,
        }
    }
    fn dialog(&mut self, ctx: &Context, database: &Path) -> Option<bool> {
        let mut cancel = false;
        let mut save = false;
        let modal = egui::Modal::new(egui::Id::new("habit_settings"))
            .frame(card().inner_margin(Margin::same(22)))
            .backdrop_color(Color32::from_black_alpha(80))
            .show(ctx, |ui| {
                ui.set_width(360.);
                cancel = style::dialog_title(ui, Icon::Bell, "习惯设置");
                ui.add_space(10.);
                field_label(ui, "习惯名称");
                ui.add(
                    TextEdit::singleline(&mut self.name)
                        .char_limit(100)
                        .desired_width(f32::INFINITY)
                        .margin(Margin::same(9)),
                );
                ui.add_space(8.);
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.remind, "每日提醒");
                    ui.add_enabled(
                        self.remind,
                        TextEdit::singleline(&mut self.time)
                            .char_limit(5)
                            .hint_text("HH:MM")
                            .desired_width(77.)
                            .margin(Margin::same(7)),
                    );
                });
                ui.add_enabled_ui(self.remind, |ui| {
                    ui.horizontal(|ui| {
                        for time in ["07:30", "12:00", "18:00", "21:00"] {
                            if ui.selectable_label(self.time == time, time).clicked() {
                                self.time = time.into();
                            }
                        }
                    });
                });
                field_label(
                    ui,
                    if self.archived {
                        "已归档，恢复后提醒才会生效。"
                    } else {
                        "按电脑本地时间提醒，当天已打卡会自动跳过。"
                    },
                );
                if let Some(e) = &self.error {
                    ui.colored_label(palette().danger, e);
                }
                ui.add_space(8.);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    save = ui.add(primary_button("保存")).clicked();
                    cancel |= ui.button("取消").clicked();
                });
            });
        if cancel || modal.should_close() {
            return Some(false);
        }
        if save {
            let result = open(database).and_then(|mut db| {
                data::update(
                    &mut db,
                    self.id,
                    data::Edit {
                        name: Some(&self.name),
                        reminder: Some(self.remind.then_some(self.time.as_str())),
                        expected_revision: Some(self.revision),
                        ..Default::default()
                    },
                )
            });
            match result {
                Ok(()) => return Some(true),
                Err(e) => self.error = Some(e.to_string()),
            }
        }
        None
    }
}

fn duration_label(seconds: u64) -> String {
    match seconds {
        0..60 => format!("{seconds} 秒"),
        60..3600 => format!("{} 分钟", seconds / 60),
        _ => format!("{}时{}分", seconds / 3600, seconds / 60 % 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starting_from_a_task_respects_running_and_paused_timers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plan.db");
        let mut activity = Activity::default();
        assert!(activity.start_task(&path, "阅读"));
        assert_eq!(activity.rail_label(), "25:00");
        assert!(!activity.start_task(&path, "开会"));
        assert!(activity.apply(&path, Command::Pause));
        activity.timer.as_mut().unwrap().elapsed_ms = 61000;
        assert!(!activity.start_task(&path, "开会"));
        assert_eq!(activity.topic, "阅读");
        assert_eq!(activity.rail_label(), "已暂停");
        assert_eq!(activity.clock(), "23:59");
        activity.stopwatch = true;
        assert_eq!(activity.clock(), "01:01");
    }

    #[test]
    fn sessions_and_checkins_survive_reopening() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let database = dir.path().join("plan.db");
        let today = Local::now().date_naive();
        let db = open(&database)?;
        db.execute("INSERT INTO habits (name) VALUES ('阅读')", [])?;
        for days in [0, 6, 7] {
            db.execute(
                "INSERT INTO checkins VALUES (1, ?1)",
                [(today - Days::new(days)).to_string()],
            )?;
        }
        drop(db);
        let mut db = open(&database)?;
        let past = Local::now() - chrono::TimeDelta::seconds(1510);
        let timer = data::control(
            &mut db,
            Command::Start {
                title: "整理资料",
                minutes: 25,
            },
            None,
            past,
        )?
        .unwrap();
        data::control(
            &mut db,
            Command::Finish,
            Some(timer.version()),
            Local::now(),
        )?;
        let stats = Stats::read(&open(&database)?, today)?;
        assert_eq!(stats.total, (1, 1500));
        assert_eq!(stats.sessions[0].1, "整理资料");
        assert_eq!(
            stats.habits[0].checked,
            [true, false, false, false, false, false, true]
        );
        assert!(!database.exists());
        Ok(())
    }
}
