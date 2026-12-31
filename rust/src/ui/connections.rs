use super::*;
use crate::{
    codex::{self, Probe, Setup},
    links::{self, Sessions, WeChat},
    mcp::http::{self, Endpoint, Listener},
};
use std::{
    sync::mpsc::{self, TryRecvError},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq)]
enum Light {
    Online,
    Idle,
    Caution,
}
impl Light {
    fn color(self) -> Color32 {
        match self {
            Self::Online => palette().online,
            Self::Idle => palette().control,
            Self::Caution => palette().amber,
        }
    }
}

fn dot(painter: &egui::Painter, point: egui::Pos2, light: Light) {
    painter.circle_filled(point, 6.8, light.color().gamma_multiply(0.14));
    painter.circle_filled(point, 3.7, light.color());
}

fn badge(ui: &mut Ui, light: Light, text: &str) {
    let color = if light == Light::Idle {
        palette().muted
    } else {
        light.color()
    };
    let (area, _) = ui.allocate_exact_size(vec2(14., 18.), Sense::hover());
    dot(ui.painter(), area.center(), light);
    ui.colored_label(color, RichText::new(text).size(13.));
}

fn entry(ui: &mut Ui, title: &str, icon: Icon, light: Light, status: &str) {
    ui.horizontal(|ui| {
        let (glyph, _) = ui.allocate_exact_size(vec2(19., 24.), Sense::hover());
        paint_icon(ui.painter(), icon, glyph.center(), palette().muted);
        ui.label(style::heading(title, 16.));
        badge(ui, light, status);
    });
}

pub(super) fn copy(ui: &mut Ui, label: &str, value: &str) -> egui::Response {
    let key = ui.id().with(("copied", label));
    let copied = ui
        .data(|d| d.get_temp::<Instant>(key))
        .is_some_and(|at| at.elapsed() < Duration::from_millis(1600));
    let width = ui
        .painter()
        .layout_no_wrap(label.to_owned(), FontId::proportional(13.5), palette().ink)
        .size()
        .x
        + 26.;
    let button =
        ui.add(Button::new(if copied { "已复制" } else { label }).min_size(vec2(width, 30.)));
    if button.clicked() {
        ui.ctx().copy_text(value.to_owned());
        ui.data_mut(|d| d.insert_temp(key, Instant::now()));
        ui.ctx().request_repaint_after(Duration::from_millis(1650));
    }
    button
}

pub(super) struct Connections {
    pub open: bool,
    monitor: links::Monitor,
    sessions: Sessions,
    signal_error: Option<String>,
    task: Option<Receiver<Probe>>,
    probe: Option<Probe>,
    probed_at: Option<Instant>,
    probe_error: Option<String>,
    program: PathBuf,
    database: PathBuf,
    port: u16,
    writable: bool,
    listener: Option<Listener>,
    endpoint: Option<Endpoint>,
    stopping: bool,
    http_error: Option<String>,
}

impl Connections {
    pub fn new(ctx: &Context, database: &std::path::Path) -> std::io::Result<Self> {
        let database = std::path::absolute(database)?;
        let program = std::env::current_exe()?;
        let monitor = links::monitor(ctx.clone(), database.clone())?;
        Ok(Self {
            open: false,
            monitor,
            sessions: Sessions::default(),
            signal_error: None,
            task: None,
            probe: None,
            probed_at: None,
            probe_error: None,
            program,
            database,
            port: http::DEFAULT_PORT,
            writable: false,
            listener: None,
            endpoint: None,
            stopping: false,
            http_error: None,
        })
    }

    pub fn background_wechat(&self) -> WeChat {
        self.sessions.wechat
    }

    fn refresh(&mut self, ctx: &Context) {
        if self.task.is_some() {
            return;
        }
        if self.monitor.0.send(()).is_err() {
            self.signal_error = Some("状态监测已停止，请重启爽记".into());
        }
        let (send, rx) = mpsc::channel();
        let ctx = ctx.clone();
        let program = self.program.clone();
        let db = self.database.clone();
        self.probe_error = None;
        self.probed_at = Some(Instant::now());
        match std::thread::Builder::new()
            .name("plan-codex-check".into())
            .spawn(move || {
                let _ = send.send(codex::check(&db, &program));
                ctx.request_repaint();
            }) {
            Ok(_) => self.task = Some(rx),
            Err(e) => self.probe_error = Some(e.to_string()),
        }
    }

    pub fn poll(&mut self, ctx: &Context) {
        loop {
            match self.monitor.1.try_recv() {
                Ok(Ok(value)) => {
                    self.sessions = value;
                    self.signal_error = None;
                }
                Ok(Err(message)) => {
                    self.signal_error = Some(message);
                    self.sessions = Sessions::default();
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.signal_error = Some("状态监测已停止，请重启爽记".into());
                    self.sessions = Sessions::default();
                    break;
                }
            }
        }
        if let Some(rx) = &self.task {
            match rx.try_recv() {
                Ok(result) => {
                    self.probe = Some(result);
                    self.task = None;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.task = None;
                    self.probe = None;
                    self.probe_error = Some("Codex 检测异常中断".into());
                }
            }
        }
        if self.open {
            if self
                .probed_at
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(45))
            {
                self.refresh(ctx);
            }
            ctx.request_repaint_after(Duration::from_secs(5));
        }
        while let Some(listener) = &self.listener {
            match listener.events.try_recv() {
                Ok(http::Event::Listening(endpoint)) => {
                    if !self.stopping {
                        self.endpoint = Some(endpoint);
                    }
                }
                Err(TryRecvError::Empty) => break,
                message => {
                    self.http_error = match message {
                        Ok(http::Event::Stopped(result)) => result.err(),
                        _ => Some("本机服务意外停止，请重新开启".into()),
                    };
                    self.endpoint = None;
                    self.listener = None;
                    self.stopping = false;
                    self.writable = false;
                }
            }
        }
    }

    fn codex_status(&self) -> (Light, &'static str) {
        if self.sessions.codex > 0 {
            return (Light::Online, "已连接");
        }
        if self.sessions.older_codex > 0 {
            return (Light::Caution, "旧版管道运行中");
        }
        if self.signal_error.is_some() {
            return (Light::Caution, "无法确认");
        }
        match self.probe.map(|p| p.setup) {
            Some(Setup::Matched) => (Light::Idle, "已配置，等待会话"),
            Some(Setup::Disabled) => (Light::Idle, "已停用"),
            Some(Setup::Other) => (Light::Caution, "配置不同"),
            _ => (Light::Idle, "未检测到会话"),
        }
    }

    fn mcp_status(&self) -> (Light, &'static str) {
        if self.endpoint.is_some() {
            (Light::Online, "本机 HTTP 已开启")
        } else if !self.sessions.http_ports.is_empty() {
            (Light::Online, "其他窗口已开启 HTTP")
        } else if self.sessions.codex + self.sessions.others > 0 {
            (Light::Online, "stdio 已连接")
        } else if self.sessions.older_codex > 0 {
            (Light::Caution, "旧版管道运行中")
        } else if self.signal_error.is_some() || self.http_error.is_some() {
            (Light::Caution, "需检查")
        } else {
            (Light::Idle, "等待客户端")
        }
    }

    fn wx_status(wx: WeChat) -> (Light, &'static str) {
        match wx {
            WeChat::Online => (Light::Online, "已连接"),
            WeChat::Reminder => (Light::Online, "后台提醒中"),
            WeChat::Retrying => (Light::Caution, "重连中"),
            #[cfg(target_os = "linux")]
            WeChat::Legacy => (Light::Caution, "后台运行 · 待确认"),
            WeChat::Connecting => (Light::Caution, "配对中"),
            WeChat::None => (Light::Idle, "未连接"),
        }
    }

    pub fn strip(&mut self, ui: &mut Ui, wx: WeChat, compact: bool) {
        let statuses = [
            ("MCP", self.mcp_status()),
            ("Codex", self.codex_status()),
            ("微信", Self::wx_status(wx)),
        ];
        let (r, button) = ui.allocate_exact_size(vec2(ui.available_width(), 37.), Sense::click());
        let p = palette();
        let border = if button.hovered() { p.accent } else { p.border };
        ui.painter().rect(
            r,
            10,
            p.surface,
            Stroke::new(1., border),
            egui::StrokeKind::Inside,
        );
        style::focus_ring(ui, &button, r, 10);
        if compact {
            paint_icon(ui.painter(), Icon::Link, r.center(), p.muted);
            dot(
                ui.painter(),
                r.right_top() + vec2(-6., 6.),
                self.mcp_status().0,
            );
        } else {
            for (idx, (label, (light, _))) in statuses.iter().enumerate() {
                let pt =
                    r.left_center() + vec2(13. + (r.width() - 12.) * [0., 0.302, 0.694][idx], 0.);
                dot(ui.painter(), pt, *light);
                ui.painter().text(
                    pt + vec2(9., 0.),
                    Align2::LEFT_CENTER,
                    *label,
                    FontId::proportional(12.5),
                    p.ink,
                );
            }
            paint_icon(
                ui.painter(),
                Icon::Chevron,
                r.right_center() - vec2(10., 0.),
                p.muted,
            );
        }
        let hint = || {
            format!(
                "连接中心\nMCP  {}\nCodex  {}\n微信  {}",
                statuses[0].1.1, statuses[1].1.1, statuses[2].1.1
            )
        };
        button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, hint()));
        if button
            .on_hover_text(hint())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            self.open = true;
            self.refresh(ui.ctx());
        }
    }

    fn codex_card(&mut self, ui: &mut Ui) {
        let (light, state) = self.codex_status();
        entry(ui, "Codex", Icon::Terminal, light, state);
        if self.task.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                field_label(ui, "正在检查本机登录和 MCP 配置…");
            });
        } else if let Some(info) = self.probe {
            let config = match info.setup {
                Setup::Matched => "已指向当前任务库",
                Setup::Other => "配置指向其他程序或任务库",
                Setup::NotFound => "未找到 plan 配置",
                Setup::Unavailable => "未找到 Codex CLI",
                Setup::Disabled => "plan 配置已停用",
                Setup::Unknown => "暂时无法确认配置",
            };
            let login = if info.logged_in {
                "ChatGPT 已登录"
            } else {
                "未确认 ChatGPT 登录"
            };
            field_label(ui, &format!("{login}   ·   {config}"));
        }
        if let Some(e) = &self.probe_error {
            ui.colored_label(palette().danger, e);
        }
        if self.sessions.older_codex > 0 {
            field_label(
                ui,
                &format!(
                    "{} 个已握手会话，另有 {} 个旧版 Codex 管道进程。",
                    self.sessions.codex, self.sessions.older_codex
                ),
            );
        } else if self.sessions.codex > 0 {
            field_label(
                ui,
                &format!("已检测到 {} 个 Codex MCP 会话。", self.sessions.codex),
            );
        }
        ui.horizontal_wrapped(|ui| {
            let cmd = self.stdio();
            copy(ui, "复制启动命令", &cmd);
            copy(
                ui,
                "复制 Codex 接入命令",
                &format!("codex mcp add plan -- {}", cmd.trim_start_matches("& ")),
            )
            .on_hover_text("手动执行此命令可能覆盖 Codex 里已有的 plan 配置，请先确认任务库。");
            if ui
                .add_enabled(self.task.is_none(), Button::new("刷新状态"))
                .clicked()
            {
                self.refresh(ui.ctx());
            }
        });
        egui::CollapsingHeader::new("查看 stdio 启动命令")
            .id_salt("stdio_details")
            .show(ui, |ui| {
                ui.label(egui::RichText::new(self.stdio()).monospace().size(12.5));
                field_label(ui, "客户端可直接启动，无需 HTTP。");
            });
    }
    fn stdio(&self) -> String {
        let prefix = if cfg!(windows) { "& " } else { "" };
        format!(
            "{prefix}{} --database {} --mcp",
            codex::shell_arg(&self.program),
            codex::shell_arg(&self.database)
        )
    }

    fn http_controls(&mut self, ui: &mut Ui) {
        let p = palette();
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("本机 HTTP").color(p.muted));
            let url = format!("http://127.0.0.1:{}/mcp", self.port);
            ui.label(RichText::new(&url).monospace().size(13.));
            field_label(ui, "本窗口未开启");
            copy(ui, "复制地址", &url);
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("端口");
            if ui
                .add(egui::DragValue::new(&mut self.port).range(1024..=65535))
                .on_hover_text("点击输入端口，或左右拖动调整")
                .changed()
            {
                self.http_error = None;
            }
            ui.selectable_value(&mut self.writable, false, "只读");
            ui.selectable_value(&mut self.writable, true, "读写");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(
                        !self.sessions.http_ports.contains(&self.port),
                        primary_button("开启本机 HTTP"),
                    )
                    .clicked()
                {
                    self.http_error = None;
                    match Listener::launch(
                        ui.ctx(),
                        self.database.clone(),
                        self.port,
                        self.writable,
                    ) {
                        Ok(listener) => self.listener = Some(listener),
                        Err(e) => self.http_error = Some(format!("启动失败 · {e}")),
                    }
                }
            });
        });
        if self.writable {
            let risk = "仅授权可信程序。可修改项目、习惯、专注和提醒，删除任务及备忘录；更新可能触发通知。";
            ui.colored_label(p.amber, RichText::new(risk).size(12.5));
        } else {
            field_label(
                ui,
                "仅限此电脑。凭密钥可读取任务、备忘录全文、习惯、专注和提醒。",
            );
        }
    }

    fn http_card(&mut self, ui: &mut Ui) {
        let (light, label) = self.mcp_status();
        entry(ui, "MCP 服务", Icon::Link, light, label);
        let p = palette();
        let mut stop = false;
        if !self.sessions.http_ports.is_empty() {
            for &port in &self.sessions.http_ports {
                ui.push_id(port, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let url = format!("http://127.0.0.1:{port}/mcp");
                        ui.label(RichText::new(&url).monospace().color(p.accent).size(14.));
                        copy(ui, "复制地址", &url);
                        field_label(ui, "其他窗口");
                    })
                });
            }
            field_label(ui, "请在开启该服务的窗口复制密钥或关闭服务。");
        }
        if let Some(endpoint) = &self.endpoint {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(&endpoint.url)
                        .monospace()
                        .color(p.accent)
                        .size(14.),
                );
                copy(ui, "复制地址", &endpoint.url);
            });
            field_label(ui, "Bearer Token   ·   仅此电脑   ·   复制后留意剪贴板历史");
            ui.horizontal_wrapped(|ui| {
                copy(ui, "复制密钥", &endpoint.token)
                    .on_hover_text("复制原始密钥。自定义请求头请使用 Authorization: Bearer <密钥>");
                stop = ui
                    .button(RichText::new("关闭 HTTP").color(p.danger))
                    .clicked();
            });
            let warning = if endpoint.writable {
                "读写 · 可修改本机数据，含删除任务、备忘录和调整提醒。"
            } else {
                "只读 · 可读取任务、备忘录全文、习惯、专注和提醒。"
            };
            ui.colored_label(p.amber, RichText::new(warning).size(12.5));
            field_label(ui, "密钥仅本次有效，关闭服务或退出此窗口后失效。");
        } else if self.listener.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(if self.stopping {
                    "正在关闭本机服务…"
                } else {
                    "正在启动本机服务…"
                });
            });
        } else if self.sessions.http_ports.is_empty() {
            self.http_controls(ui);
        } else {
            ui.collapsing("在本窗口使用其他端口", |ui| {
                self.http_controls(ui)
            });
        }
        if stop {
            self.endpoint = None;
            self.stopping = true;
            self.listener.as_mut().expect("running HTTP").stop();
        }
        if self.sessions.others > 0 {
            field_label(
                ui,
                &format!("另有 {} 个本机 stdio 客户端。", self.sessions.others),
            );
        }
        if let Some(error) = &self.http_error {
            ui.colored_label(p.danger, error);
        }
    }

    pub fn dialog(
        &mut self,
        ctx: &Context,
        wx: WeChat,
        drawer: &mut drawer::SettingsDrawer,
    ) -> bool {
        if !self.open {
            return false;
        }
        let mut close = false;
        let mut open_wechat = false;
        let output = drawer.show(ctx, "connections", 544., |ui| {
                close = style::dialog_title(ui, Icon::Link, "连接中心");
                ui.add_space(5.);
                egui::ScrollArea::vertical()
                    .max_height(ui.available_height())
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        let section = || {
                            Frame::new()
                                .fill(palette().canvas)
                                .corner_radius(12)
                                .inner_margin(Margin::same(14))
                        };
                        section().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            self.http_card(ui);
                        });
                        section().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            self.codex_card(ui);
                        });
                        section().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            let (light, label) = Self::wx_status(wx);
                            ui.horizontal(|ui| {
                                entry(ui, "微信", Icon::Chat, light, label);
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    open_wechat = ui.button("微信设置").clicked();
                                });
                            });
                            field_label(
                                ui,
                                match wx {
                                    WeChat::Reminder=>"已保留微信提醒。关窗后不处理聊天，发送「断开连接」或关闭通知设置里的微信提醒可停止。",
                                    WeChat::Online => {
                                        "可在通知中心开启微信提醒。"
                                    }
                                    WeChat::Retrying => "正在重新连接，请检查网络。",
                                    WeChat::Connecting => "请到微信设置完成扫码和配对。",
                                    #[cfg(target_os = "linux")]
                                    WeChat::Legacy => {
                                        "旧版后台运行中，请在原窗口确认是否在线。"
                                    }
                                    WeChat::None => "打开微信设置，扫码连接。",
                                },
                            );
                        });
                        if let Some(error) = &self.signal_error {
                            ui.colored_label(palette().danger, error);
                        }
                    });
            });
        if open_wechat || close || output.should_close() {
            self.open = false;
            if self.listener.is_none() {
                self.writable = false;
            }
        }
        open_wechat
    }
}
pub(super) fn wechat_dot(ui: &Ui, button: &egui::Response, wx: WeChat) {
    if wx != WeChat::None {
        dot(
            ui.painter(),
            button.rect.right_top() + vec2(-5., 7.),
            Connections::wx_status(wx).0,
        );
    }
}
