use super::*;
use crate::links::{self, Kind, WeChat};
use crate::wechat::{self, Link, State};
use qrcode::QrCode;
use std::sync::mpsc::TryRecvError;

#[derive(Default)]
pub(super) struct Weixin {
    pub open: bool,
    pub show_notifications: bool,
    allow_plan: bool,
    push: bool,
    link: Option<Link>,
    state: State,
    qr: Option<egui::TextureHandle>,
    pin: String,
    signal: Option<(Kind, tempfile::NamedTempFile)>,
    pub(super) signal_error: Option<String>,
}

impl Weixin {
    pub fn session(&self) -> Option<&str> {
        self.link
            .as_ref()
            .filter(|_| self.connected())
            .map(|l| l.session_id.as_str())
    }
    pub fn detach(&mut self, settings: &crate::reminders::Settings) -> Option<Link> {
        if settings.background
            && settings.wechat_session.is_some()
            && settings.wechat_session.as_deref() == self.session()
        {
            let mut link = self.link.take().unwrap();
            link.background(matches!(self.state, State::Retrying));
            Some(link)
        } else {
            None
        }
    }

    pub fn connected(&self) -> bool {
        matches!(
            self.state,
            State::Online | State::Thinking | State::Retrying
        )
    }

    fn stop(&mut self) {
        self.link = None;
        self.signal = None;
        self.signal_error = None;
        self.allow_plan = false;
        self.push = false;
        self.qr = None;
        self.pin.clear();
        self.state = State::Offline;
    }

    pub(super) fn status(&self, background: WeChat) -> WeChat {
        match self.state {
            State::Online | State::Thinking => WeChat::Online,
            State::Retrying => WeChat::Retrying,
            State::Offline | State::Error(_) => background,
            _ => WeChat::Connecting,
        }
    }
    pub(super) fn poll(&mut self, ctx: &Context, database: &std::path::Path) {
        while let Some(link) = &self.link {
            let mut state = match link.states.try_recv() {
                Ok(event) => event,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => State::Error("连接已结束，请重新连接。"),
            };
            self.qr = None;
            if let State::Qr(content) = &state {
                if let Ok(code) = QrCode::new(content.as_bytes()) {
                    let n = code.width() + 8;
                    let mut image = egui::ColorImage::filled([n, n], Color32::WHITE);
                    for y in 0..code.width() {
                        for x in 0..code.width() {
                            if code[(x, y)] == qrcode::Color::Dark {
                                image[(x + 4, y + 4)] = Color32::BLACK;
                            }
                        }
                    }
                    self.qr =
                        Some(ctx.load_texture("wechat_qr", image, egui::TextureOptions::NEAREST));
                } else {
                    state = State::Error("微信二维码内容无效，请重新连接。");
                }
            }
            if matches!(state, State::Error(_) | State::Offline) {
                self.stop();
            }
            let kind = match state {
                State::Online | State::Thinking => Some(Kind::WeChat),
                State::Retrying => Some(Kind::Retrying),
                _ => None,
            };
            if self.signal.as_ref().map(|(k, _)| *k) != kind {
                self.signal = None;
                self.signal_error = None;
                if let Some(kind) = kind {
                    match links::register(database, kind) {
                        Ok(file) => self.signal = Some((kind, file)),
                        Err(e) => {
                            self.signal_error = Some(format!("无法向其他窗口显示微信状态 · {e}"))
                        }
                    }
                }
            }
            self.state = state;
        }
    }

    pub fn dialog(&mut self, ctx: &Context, database: &std::path::Path, background: WeChat) {
        if !self.open {
            return;
        }
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::new("weixin"))
            .frame(card().inner_margin(Margin::same(22)))
            .backdrop_color(Color32::from_black_alpha(70))
            .show(ctx, |ui| {
                ui.set_width(374.);
                close = style::dialog_title(ui, Icon::Chat, "微信对话");
                ui.add_space(5.);
                if self.link.is_none() && background != WeChat::None {
                    let warning="检测到其他爽记窗口正在运行微信。重新扫码可能替换现有连接，管理原连接请回到配对窗口。";
                    ui.colored_label(palette().amber, warning);
                }
                if let Some(error)=&self.signal_error {
                    ui.colored_label(palette().amber,error);
                }
                self.contents(ui, database);
                if self.link.is_some() {
                    ui.add_space(8.);
                    if ui
                        .button(if self.connected() {
                            "断开连接"
                        } else {
                            "取消连接"
                        })
                        .clicked()
                    {
                        self.stop();
                    }
                }
            });
        if close || modal.should_close() {
            self.open = false;
            if !self.connected() {
                self.stop();
            }
        }
    }
    fn contents(&mut self, ui: &mut Ui, database: &std::path::Path) {
        match &self.state {
            State::Offline | State::Error(_) => {
                if let State::Error(reason) = self.state {
                    ui.colored_label(palette().danger, reason);
                }
                ui.label("通过微信 ClawBot 与这台电脑上登录的 ChatGPT 对话。");
                Frame::new()
                    .fill(palette().side)
                    .corner_radius(8)
                    .inner_margin(Margin::same(12))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        field_label(ui, "连接步骤");
                        ui.label("1   用本人微信扫码，确认绑定");
                        ui.label("2   把电脑显示的配对码发给 ClawBot");
                        ui.label("3   在微信私聊中直接提问或追问");
                    });
                ui.label("消息会发给 OpenAI，并通过微信自动回复，使用当前账号的 Codex 额度。");
                #[cfg(target_os = "linux")]
                ui.checkbox(&mut self.push, "允许本机通过爽记主动推送微信");
                if self.push {
                    field_label(
                        ui,
                        "Codex 和本机同一用户下的程序可直接发文字给配对私聊，无需逐条确认。断开后停止。",
                    );
                }
                ui.checkbox(&mut self.allow_plan, "允许操作爽记");
                let help = if self.allow_plan {
                    "允许已配对的微信查看本机任务和备忘录（含正文）。新增或修改须在微信确认，不支持删除。"
                } else {
                    "聊天保留最近 6 轮上下文。电脑须联网并保持爽记运行。"
                };
                ui.label(RichText::new(help).size(13.).color(palette().muted));
                ui.add_space(6.);
                if ui.add(primary_button("获取微信二维码")).clicked() {
                    match wechat::start(
                        ui.ctx().clone(),
                        self.allow_plan.then(|| database.to_owned()),
                        self.push.then(|| database.to_owned()),
                        Some(database.to_owned()),
                    ) {
                        Ok(link) => {
                            self.link = Some(link);
                            self.state = State::Loading;
                        }
                        Err(_) => self.state = State::Error("无法启动微信连接。"),
                    }
                }
            }
            State::Loading => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("正在连接微信…");
                });
            }
            State::Qr(_) => {
                ui.vertical_centered(|ui| {
                    let qr = self.qr.as_ref().unwrap();
                    let pixels = qr.size()[0] as f32;
                    let scale = (225. * ui.ctx().pixels_per_point() / pixels)
                        .floor()
                        .max(1.);
                    let side = pixels * scale / ui.ctx().pixels_per_point();
                    ui.image((qr.id(), vec2(side, side)));
                    ui.label("请用本人微信扫一扫，在手机上确认绑定。");
                    field_label(ui, "不要转发二维码。若微信已有机器人，请留意更换绑定提示。");
                });
            }
            State::Scanned => {
                ui.label("已扫码，请在微信中确认。");
            }
            State::Pin => {
                ui.label("请在下方输入微信手机端显示的数字验证码。");
                let input = ui.add(
                    TextEdit::singleline(&mut self.pin)
                        .password(true)
                        .char_limit(12),
                );
                let enter = input.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                let valid = !self.pin.is_empty() && self.pin.bytes().all(|c| c.is_ascii_digit());
                if ui.add_enabled(valid, primary_button("验证")).clicked() || valid && enter {
                    if self
                        .link
                        .as_ref()
                        .unwrap()
                        .verify(std::mem::take(&mut self.pin))
                    {
                        self.state = State::Loading;
                    } else {
                        self.stop();
                        self.state = State::Error("会话已结束，请重新连接。");
                    }
                }
            }
            State::Pair { code, attempts } => {
                if *attempts > 0 {
                    ui.colored_label(
                        palette().danger,
                        format!("配对码不正确，还可尝试 {} 次。", 5 - attempts),
                    );
                }
                ui.label("请在 3 分钟内把下面的配对码发给微信里的 ClawBot。");
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new(code)
                            .monospace()
                            .size(32.)
                            .color(palette().accent),
                    );
                });
                ui.label("通过配对后才会开始对话。请勿将配对码发给他人。");
            }
            State::Online | State::Thinking | State::Retrying => {
                if matches!(self.state, State::Online) {
                    ui.colored_label(palette().accent, "已连接 · 仅限已配对的微信私聊");
                } else if matches!(self.state, State::Thinking) {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("ChatGPT 正在回答…");
                    });
                } else {
                    ui.colored_label(palette().amber, "网络异常，正在重连…");
                }
                if self.push {
                    ui.label("本机主动推送已开启 · 仅限当前配对私聊");
                }
                if self.allow_plan {
                    ui.label("已授权爽记 · 可以查任务和备忘录。修改需确认。");
                }
                if ui.button("设置微信私聊提醒").clicked() {
                    self.show_notifications = true;
                    self.open = false;
                }
                ui.label("发送「新对话」清空最近 6 轮上下文，发送「断开连接」结束会话。");
                ui.label(
                    RichText::new(
                        "关闭此面板可继续使用。断开后会清除本次凭证，微信端的绑定可在手机上管理。",
                    )
                    .color(palette().muted)
                    .size(13.),
                );
            }
        }
    }
}
