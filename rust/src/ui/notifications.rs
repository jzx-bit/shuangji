use super::*;
use crate::{
    activity as data,
    reminders::{
        self, Notice, Settings,
        runtime::{self, Report},
    },
};
use anyhow::Result;
use std::{
    path::Path,
    time::{Duration, Instant},
};

pub(super) struct Center {
    pub open: bool,
    panel: Page,
    monitor: runtime::Monitor,
    report: Option<Report>,
    edit: Option<(Settings, Settings)>,
    error: Option<String>,
    service_error: Option<String>,
    banner: Option<(i64, i64, Instant)>,
    test: Option<std::thread::JoinHandle<Result<()>>>,
    test_result: Option<Result<(), String>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Recent,
    Next,
    Settings,
}
enum Action {
    Open(Notice),
    Check(Notice),
    Read(i64, u32),
    All,
    Pair,
    Save,
}

pub(super) fn reminder_name(value: Option<i32>) -> String {
    match value {
        None => "跟随通知设置".into(),
        Some(-1) => "不提醒".into(),
        Some(0) => "准时提醒".into(),
        Some(n) if n % 1440 == 0 => format!("提前 {} 天", n / 1440),
        Some(n) if n % 60 == 0 => format!("提前 {} 小时", n / 60),
        Some(n) => format!("提前 {n} 分钟"),
    }
}

pub(super) fn task_reminder(ui: &mut Ui, editor: &mut Draft) {
    let old = editor.fields.reminder_minutes;
    let timed = editor.due.trim().len() > 10;
    ui.horizontal_wrapped(|ui| {
        field_label(ui, "到期提醒");
        egui::ComboBox::from_id_salt("task_lead")
            .height(365.)
            .selected_text(reminder_name(old))
            .width(135.)
            .show_ui(ui, |ui| {
                for value in [
                    None,
                    Some(-1),
                    Some(0),
                    Some(5),
                    Some(10),
                    Some(15),
                    Some(30),
                    Some(60),
                    Some(1440),
                ] {
                    ui.selectable_value(
                        &mut editor.fields.reminder_minutes,
                        value,
                        reminder_name(value),
                    );
                }
            });
        if !timed && editor.fields.reminder_minutes != Some(-1) {
            field_label(ui, "填写 HH:MM 可提前提醒");
        }
    });
    editor.dirty |= editor.fields.reminder_minutes != old;
}

impl Center {
    pub(super) fn new(ctx: &Context, path: &Path) -> std::io::Result<Self> {
        Ok(Self {
            open: false,
            panel: Page::Recent,
            monitor: runtime::watch(ctx, path)?,
            report: None,
            edit: None,
            error: None,
            service_error: None,
            banner: None,
            test: None,
            test_result: None,
        })
    }

    pub(super) fn bell(&mut self, ui: &mut Ui) {
        let unread = self.report.as_ref().map_or(0, |r| r.unread);
        let (r, button) = ui.allocate_exact_size(vec2(30., 30.), Sense::click());
        let p = palette();
        if button.hovered() || self.open {
            ui.painter().rect_filled(r, 9, p.selected);
        }
        paint_icon(
            ui.painter(),
            Icon::Bell,
            r.center(),
            if button.hovered() { p.accent } else { p.muted },
        );
        let error = self.service_error.is_some();
        if unread > 0 || error {
            let at = r.right_top() + vec2(-5., 5.);
            ui.painter().circle_filled(at, 6., p.nav);
            ui.painter()
                .circle_filled(at, 4.2, if error { p.amber } else { p.danger });
        }
        let text = format!("通知中心 · {unread} 条未读");
        button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &text));
        style::focus_ring(ui, &button, r, 9);
        if button
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(text)
            .clicked()
        {
            self.open = true;
            self.panel = Page::Recent;
            self.error = None;
            self.edit = None;
            self.refresh();
        }
    }

    pub(super) fn show_banner(&mut self, ctx: &Context) {
        let Some((id, fired, until)) = self.banner else {
            return;
        };
        let now = Instant::now();
        let notice = self.report.as_ref().and_then(|r| {
            r.notices
                .iter()
                .find(|n| n.id == id && n.fired == fired && !n.seen)
        });
        let Some(n) = notice.filter(|_| now < until) else {
            self.banner = None;
            return;
        };
        ctx.request_repaint_after(until - now);
        let (heading, body) = reminders::message(
            std::slice::from_ref(n),
            self.report.as_ref().unwrap().settings.show_titles,
        );
        let p = palette();
        let mut dismiss = false;
        let mut open = false;
        egui::Area::new("notification_banner".into())
            .order(egui::Order::Foreground)
            .movable(false)
            .anchor(Align2::RIGHT_TOP, vec2(-20., 48.))
            .show(ctx, |ui| {
                card()
                    .stroke(Stroke::new(1., p.accent))
                    .inner_margin(Margin::same(14))
                    .show(ui, |ui| {
                        ui.set_width(335.);
                        ui.horizontal(|ui| {
                            let (r, _) = ui.allocate_exact_size(vec2(23., 30.), Sense::hover());
                            paint_icon(ui.painter(), Icon::Bell, r.center(), p.accent);
                            ui.label(style::heading(heading, 16.));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                dismiss = icon_button(ui, Icon::Close, "收起提醒").clicked();
                                open = ui.button("查看").clicked();
                            });
                        });
                        ui.add(egui::Label::new(body).wrap());
                    });
            });
        if dismiss || open {
            self.banner = None;
        }
        if open {
            self.open = true;
            self.panel = Page::Recent;
            self.edit = None;
            self.error = None;
            self.refresh();
        }
    }

    pub(super) fn settings(&mut self) {
        self.open = true;
        self.panel = Page::Settings;
        self.error = None;
        self.edit = None;
        self.refresh();
    }

    fn refresh(&mut self) {
        if self.monitor.refresh.send(()).is_err() {
            self.service_error = Some("提醒监测已停止，请重新打开爽记".into());
        }
    }

    fn dialog(
        &mut self,
        ctx: &Context,
        pair: Option<&str>,
        other: crate::links::WeChat,
        drawer: &mut drawer::SettingsDrawer,
    ) -> Option<Action> {
        if !self.open {
            return None;
        }
        self.banner = None;
        if let Some(job) = self.test.as_ref() {
            if job.is_finished() {
                self.test_result = Some(
                    self.test
                        .take()
                        .unwrap()
                        .join()
                        .map_err(|_| "通知测试中断".to_string())
                        .and_then(|result| result.map_err(|e| e.to_string())),
                );
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
        let mut close = false;
        let mut action = None;
        let modal = drawer.show(ctx, "notification_center", 510., |ui| {
            close = style::dialog_title(ui, Icon::Bell, "通知中心");
            ui.add_space(6.);
            if let Some(error) = &self.service_error {
                ui.colored_label(palette().danger, error);
            }
            let Some(report) = &self.report else {
                ui.spinner();
                return;
            };
            ui.horizontal(|ui| {
                let recent = if report.unread > 0 {
                    format!("最近  {}", report.unread)
                } else {
                    "最近".into()
                };
                ui.selectable_value(&mut self.panel, Page::Recent, recent);
                ui.selectable_value(&mut self.panel, Page::Next, "即将提醒");
                ui.selectable_value(&mut self.panel, Page::Settings, "通知设置");
                if self.panel == Page::Recent && report.unread > 0 {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("全部已读").clicked() {
                            action = Some(Action::All);
                        }
                    });
                }
            });
            ui.add_space(7.);
            let footer = if self.panel == Page::Settings && self.test_result.is_some()
                || self.error.is_some()
            {
                116.
            } else {
                74.
            };
            let height = (ui.available_height() - footer).max(140.);
            egui::ScrollArea::vertical()
                .id_salt(("notices", self.panel as u8))
                .max_height(height)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_min_height(228.);
                    style::reveal(ui, self.panel as u8);
                    match self.panel {
                        Page::Recent => {
                            if report.notices.is_empty() {
                                empty(ui, "暂无提醒", "可为任务和习惯设置提醒。");
                            }
                            for notice in &report.notices {
                                row(
                                    ui,
                                    notice,
                                    &mut action,
                                    pair.is_some()
                                        || matches!(
                                            other,
                                            crate::links::WeChat::Reminder
                                                | crate::links::WeChat::Online
                                        ),
                                );
                            }
                        }
                        Page::Next => {
                            field_label(ui, "未来 24 小时 · 最近 5 条");
                            if report.upcoming.is_empty() {
                                empty(
                                    ui,
                                    "接下来没有提醒",
                                    "完成任务或打卡后，对应提醒会自动取消。",
                                );
                            }
                            for event in &report.upcoming {
                                Frame::new()
                                    .fill(palette().soft)
                                    .inner_margin(Margin::same(13))
                                    .corner_radius(12)
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            ui.colored_label(
                                                palette().accent,
                                                event.scheduled.format("%m/%d  %H:%M").to_string(),
                                            );
                                            field_label(
                                                ui,
                                                match event.kind {
                                                    "habit" => "习惯打卡",
                                                    "focus" => "专注结束",
                                                    "task" if event.advance => "提前提醒",
                                                    _ => "到期提醒",
                                                },
                                            );
                                            ui.add(egui::Label::new(&event.title).truncate())
                                                .on_hover_text(&event.title);
                                        });
                                    });
                            }
                        }
                        Page::Settings => {
                            let (_, editing) = self.edit.get_or_insert_with(|| {
                                (report.settings.clone(), report.settings.clone())
                            });
                            if controls(ui, editing, pair, other) {
                                action = Some(Action::Pair);
                            }
                        }
                    }
                });
            if self.panel == Page::Settings
                && let Some(result) = &self.test_result
            {
                match result {
                    Ok(()) => field_label(
                        ui,
                        "已提交系统。没看到横幅时，请检查系统通知权限和勿扰模式。",
                    ),
                    Err(e) => {
                        ui.colored_label(palette().danger, format!("测试失败 · {e}"));
                    }
                }
            }
            if let Some(error) = &self.error {
                ui.colored_label(palette().danger, error);
            }
            ui.separator();
            ui.horizontal(|ui| {
                if self.panel == Page::Settings {
                    let label = if self.test.is_some() {
                        "正在测试…"
                    } else {
                        "测试电脑通知"
                    };
                    if ui
                        .add_enabled(self.test.is_none(), Button::new(label))
                        .on_hover_text("只向本机发送一条测试通知，不发送微信")
                        .clicked()
                    {
                        self.test_result = None;
                        match std::thread::Builder::new()
                            .name("plan-test-notification".into())
                            .spawn(reminders::test_desktop)
                        {
                            Ok(job) => self.test = Some(job),
                            Err(e) => self.test_result = Some(Err(e.to_string())),
                        }
                        ctx.request_repaint();
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(primary_button("保存设置")).clicked() {
                            action = Some(Action::Save);
                        }
                        close |= ui.button("取消").clicked();
                    });
                } else {
                    field_label(
                        ui,
                        if report.settings.background {
                            "关窗后继续提醒 · 电脑需保持运行"
                        } else {
                            "仅在爽记运行时提醒"
                        },
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("设置提醒").clicked() {
                            self.panel = Page::Settings;
                        }
                    });
                }
            });
        });
        if close || modal.should_close() {
            self.open = false;
            self.edit = None;
            return None;
        }
        action
    }
}

fn empty(ui: &mut Ui, title: &str, detail: &str) {
    ui.add_space(60.);
    ui.vertical_centered(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(44., 44.), Sense::hover());
        ui.painter()
            .circle_filled(r.center(), 22., palette().selected);
        paint_icon(ui.painter(), Icon::Bell, r.center(), palette().accent);
        ui.label(style::heading(title, 17.));
        field_label(ui, detail);
    });
}

fn controls(
    ui: &mut Ui,
    s: &mut Settings,
    pair: Option<&str>,
    other: crate::links::WeChat,
) -> bool {
    let mut go_pair = false;
    let section = || {
        Frame::new()
            .fill(palette().canvas)
            .inner_margin(Margin::same(13))
            .corner_radius(12)
    };
    section().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(style::heading("提醒时间", 15.));
        ui.add(style::toggle("任务到期", &mut s.tasks));
        if s.tasks {
            ui.horizontal(|ui| {
                ui.label("提前");
                ui.add(
                    egui::DragValue::new(&mut s.lead_minutes)
                        .range(0..=10080)
                        .suffix(" 分钟"),
                );
                field_label(ui, "0 表示准时");
            });
            if s.lead_minutes > 0 {
                field_label(ui, "到点未完成再提醒。错过提前时间才新建的，仅到点提醒。");
            }
        }
        let mut all = s.all_day_time.is_some();
        if ui
            .add_enabled(s.tasks, style::toggle("全天任务", &mut all))
            .on_hover_text("为仅设置了日期的任务指定提醒时间")
            .changed()
        {
            s.all_day_time = all.then(|| "09:00".into());
        }
        if let Some(value) = &mut s.all_day_time {
            ui.horizontal(|ui| {
                ui.label("提醒时间");
                ui.add_enabled(
                    s.tasks,
                    TextEdit::singleline(value)
                        .desired_width(66.)
                        .char_limit(5)
                        .hint_text("HH:MM"),
                );
            });
        }
        ui.add(style::toggle("习惯打卡", &mut s.habits))
            .on_hover_text("在习惯列表中分别设置提醒时间");
        ui.add(style::toggle("专注结束", &mut s.focus));
    });
    section().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(style::heading("接收方式", 15.));
        ui.add(style::toggle("电脑系统通知", &mut s.desktop));
        ui.add(style::toggle("关闭窗口后继续提醒", &mut s.background));
        ui.add(style::toggle("电脑和微信显示标题", &mut s.show_titles));
        if s.show_titles {
            ui.colored_label(
                palette().amber,
                RichText::new("锁屏时他人可能看到标题，不含正文。").size(12.5),
            );
        }
        let mut wx = s.wechat_session.is_some();
        let here = pair.is_some() && s.wechat_session.as_deref() == pair;
        if ui
            .add_enabled(pair.is_some() || wx, style::toggle("微信私聊提醒", &mut wx))
            .changed()
        {
            s.wechat_session = if wx { pair.map(str::to_owned) } else { None };
        }
        if pair.is_none() && !wx {
            if other == crate::links::WeChat::Online {
                field_label(ui, "请在配对窗口开启");
            } else if ui.button("保存并打开微信设置").clicked() {
                go_pair = true;
            }
        }
        if wx
            && !here
            && let Some(id) = pair
            && ui.button("改用当前配对微信").clicked()
        {
            s.wechat_session = Some(id.to_owned());
        }
        if wx
            && !here
            && pair.is_none()
            && !matches!(
                other,
                crate::links::WeChat::Reminder | crate::links::WeChat::Online
            )
        {
            ui.colored_label(
                palette().amber,
                "微信已离线。请重新配对后选择「改用当前配对微信」。",
            );
        }
        if wx
            && pair.is_none()
            && matches!(other, crate::links::WeChat::None)
            && ui.button("保存并打开微信设置").clicked()
        {
            go_pair = true;
        }
        let hint = if wx && s.background {
            "关窗只保留配对私聊提醒，聊天和通用推送会停止。手机发送「断开连接」可断开。"
        } else if pair.is_none() && !wx {
            "在此窗口配对即可，无需开启通用推送。"
        } else {
            "仅向此次配对的本人私聊发送，重新配对需再次确认。"
        };
        field_label(ui, hint);
    });
    go_pair
}

fn row(ui: &mut Ui, n: &Notice, action: &mut Option<Action>, online: bool) {
    let p = palette();
    Frame::new()
        .fill(if n.seen { p.soft } else { p.selected })
        .inner_margin(Margin::same(12))
        .corner_radius(12)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let kind = match n.kind.as_str() {
                    "habit" => "习惯",
                    "focus" => "专注",
                    "task" if n.advance => "提前提醒",
                    _ => "任务",
                };
                field_label(ui, kind);
                let title = if n.title.is_empty() {
                    "自由专注"
                } else {
                    &n.title
                };
                let button = ui.add(
                    egui::Label::new(style::heading(title, 15.))
                        .truncate()
                        .sense(Sense::click()),
                );
                if button
                    .on_hover_text(title)
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    *action = Some(Action::Open(n.clone()))
                }
            });
            ui.horizontal_wrapped(|ui| {
                let stamp = n
                    .later
                    .map(|s| {
                        format!(
                            "稍后 {}",
                            chrono::DateTime::from_timestamp(s, 0)
                                .unwrap()
                                .with_timezone(&Local)
                                .format("%H:%M")
                        )
                    })
                    .unwrap_or_else(|| n.due.replace('T', " ").chars().take(16).collect());
                field_label(ui, &stamp);
                if n.kind == "habit" && ui.small_button("打卡").clicked() {
                    *action = Some(Action::Check(n.clone()))
                }
                if n.kind == "task" && ui.small_button("查看任务").clicked() {
                    *action = Some(Action::Open(n.clone()))
                }
                if n.kind != "focus" && ui.small_button("稍后 10 分钟").clicked() {
                    *action = Some(Action::Read(n.id, 10))
                }
                if (!n.seen || n.later.is_some())
                    && ui
                        .small_button(if n.later.is_some() {
                            "取消推迟"
                        } else {
                            "已读"
                        })
                        .clicked()
                {
                    *action = Some(Action::Read(n.id, 0))
                }
            });
            let fired = chrono::DateTime::from_timestamp(n.fired, 0)
                .unwrap()
                .with_timezone(&Local);
            ui.horizontal_wrapped(|ui| {
                field_label(ui, &format!("{} 触发", fired.format("%m/%d %H:%M:%S")));
                if n.desktop == 2 {
                    field_label(ui, "已提交系统");
                }
                if n.wx == 2 {
                    field_label(ui, "微信已提交");
                }
            });
            for (name, state) in [("电脑", n.desktop), ("微信", n.wx)] {
                match state {
                    3 | 4 => {
                        ui.colored_label(
                            p.amber,
                            RichText::new(format!("{name}通知未确认送达，未重复发送")).size(12.),
                        );
                    }
                    1 if n.fired < Local::now().timestamp() - 1800 => {
                        field_label(ui, &format!("{name}通知已过发送时限"));
                    }
                    1 if name == "微信" && !online => {
                        ui.colored_label(p.amber, RichText::new("微信未连接，未发送").size(12.5));
                    }
                    1 if n.fired < Local::now().timestamp() - 15 => {
                        field_label(ui, &format!("{name}通知待送达，请检查连接"))
                    }
                    _ => {}
                }
            }
        });
}

impl PlanApp {
    pub(super) fn poll_notifications(&mut self, ctx: &Context) {
        let center = &mut self.notifications;
        while let Ok(result) = center.monitor.updates.try_recv() {
            match result {
                Err(e) => center.service_error = Some(e),
                Ok(report) => {
                    center.service_error = None;
                    // A deadline replaces its advance in the inbox, so the unread
                    // count can stay the same even though a new notice has fired.
                    if !center.open
                        && let Some(old) = &center.report
                        && let Some(n) = report.notices.iter().find(|n| {
                            !n.seen
                                && !old
                                    .notices
                                    .iter()
                                    .any(|prev| prev.id == n.id && prev.fired == n.fired)
                        })
                    {
                        center.banner =
                            Some((n.id, n.fired, Instant::now() + Duration::from_secs(18)));
                    }
                    if center.report.as_ref().is_none_or(|old| {
                        old.timer != report.timer || old.activity_epoch != report.activity_epoch
                    }) {
                        self.activity.sync(report.timer.clone());
                    }
                    center.report = Some(report);
                    ctx.request_repaint();
                }
            }
        }
    }
    pub(super) fn notification_dialog(&mut self, ctx: &Context) {
        let Some(action) = self.notifications.dialog(
            ctx,
            self.weixin.session(),
            self.connections.background_wechat(),
            &mut self.settings_drawer,
        ) else {
            return;
        };
        let result = (|| -> Result<()> {
            match action {
                Action::Read(id, minutes) => reminders::mark(
                    &reminders::open(&self.database)?,
                    id,
                    minutes,
                    Local::now().timestamp(),
                )?,
                Action::Check(n) => {
                    data::checkin(
                        &mut data::open(&self.database)?,
                        n.item,
                        n.due[..10].parse()?,
                        true,
                    )?;
                    self.activity.refresh();
                }
                Action::All => {
                    let db = reminders::open(&self.database)?;
                    reminders::read_all(&db)?;
                }
                Action::Save | Action::Pair => {
                    let (before, settings) = self.notifications.edit.as_ref().unwrap();
                    anyhow::ensure!(
                        settings.wechat_session == before.wechat_session
                            || settings.wechat_session.is_none()
                            || settings.wechat_session.as_deref() == self.weixin.session(),
                        "微信配对已变化，请重新打开通知设置"
                    );
                    settings.save(&mut data::open(&self.database)?, before)?;
                    self.notifications.edit = None;
                    self.notifications.open = false;
                    if matches!(action, Action::Pair) {
                        self.weixin.open = true;
                    }
                }
                Action::Open(n) => {
                    reminders::mark(
                        &reminders::open(&self.database)?,
                        n.id,
                        0,
                        Local::now().timestamp(),
                    )?;
                    self.notifications.open = false;
                    match n.kind.as_str() {
                        "task" => {
                            if let Some(i) = self.snapshot.tasks.iter().position(|t| t.id == n.item)
                            {
                                self.reveal_task(ctx, i);
                            }
                        }
                        "habit" => self.select_view(View::Habits),
                        _ => self.select_view(View::Focus),
                    }
                }
            }
            Ok(())
        })();
        self.notifications.error = result.err().map(|e| e.to_string());
        self.notifications.refresh();
        ctx.request_repaint();
    }
}
