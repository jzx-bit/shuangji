// Personal Weixin iLink text messages. No inbound listener or credentials on disk.
pub(crate) mod chatgpt;
mod plan;
#[cfg(target_os = "linux")]
pub(crate) mod push;
use std::path::PathBuf;

use base64::prelude::{BASE64_STANDARD, Engine};
use eframe::egui::Context;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, Sender},
    },
    time::{Duration, Instant},
};
use url::Url;

const HOST: &str = "https://ilinkai.weixin.qq.com";
const VERSION: &str = concat!("3.0.0/plan-", env!("CARGO_PKG_VERSION"));
const EXPIRED: &str = "连接已过期，请重新扫码。";
const INVALID: &str = "微信返回的绑定信息不完整或不兼容，连接已停止。";
const NETWORK: &str = "微信服务暂时不可用，请检查网络后重试。";
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Default)]
pub enum State {
    #[default]
    Offline,
    Loading,
    Qr(String),
    Scanned,
    Pin,
    Pair {
        code: String,
        attempts: u8,
    },
    Online,
    Thinking,
    Retrying,
    Error(&'static str),
}

struct Mode {
    context: Mutex<Option<Context>>,
    reminder_only: std::sync::atomic::AtomicBool,
}

impl Mode {
    fn repaint(&self) {
        if let Some(ctx) = self.context.lock().unwrap().as_ref() {
            ctx.request_repaint();
        }
    }
    fn background(&self) -> bool {
        self.reminder_only
            .load(std::sync::atomic::Ordering::Acquire)
    }
}

pub struct Link {
    pub session_id: String,
    retrying: bool,
    mode: Arc<Mode>,
    pub states: Receiver<State>,
    live: Option<Arc<()>>,
    pin: Option<Sender<String>>,
    cli: Arc<Mutex<()>>,
}

impl Link {
    pub fn background(&mut self, retrying: bool) {
        self.retrying = retrying;
        self.mode
            .reminder_only
            .store(true, std::sync::atomic::Ordering::Release);
        self.mode.context.lock().unwrap().take();
    }
    pub fn background_state(&mut self) -> Option<crate::links::Kind> {
        loop {
            match self.states.try_recv() {
                Ok(State::Offline | State::Error(_)) | Err(mpsc::TryRecvError::Disconnected) => {
                    return None;
                }
                Ok(State::Retrying) => self.retrying = true,
                Ok(State::Online) => self.retrying = false,
                Err(mpsc::TryRecvError::Empty) => {
                    return Some(if self.retrying {
                        crate::links::Kind::Retrying
                    } else {
                        crate::links::Kind::Reminder
                    });
                }
                Ok(_) => {}
            }
        }
    }
    pub fn verify(&self, pin: String) -> bool {
        self.pin.as_ref().unwrap().send(pin).is_ok()
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.live.take();
        self.pin.take();
        // Wait only for the local subprocess to be reaped, never for the HTTP long poll.
        drop(self.cli.lock());
    }
}

struct Worker {
    mode: Arc<Mode>,
    session_id: String,
    states: Sender<State>,
    live: std::sync::Weak<()>,
    pin: Receiver<String>,
    agent: ureq::Agent,
    cli: Arc<Mutex<()>>,
}

pub fn start(
    ctx: Context,
    database: Option<PathBuf>,
    push_path: Option<PathBuf>,
    reminder_path: Option<PathBuf>,
) -> std::io::Result<Link> {
    let live = Arc::new(());
    let mode = Arc::new(Mode {
        context: Mutex::new(Some(ctx)),
        reminder_only: false.into(),
    });
    let worker_mode = mode.clone();
    let session_id = format!(
        "{:016x}",
        getrandom::u64().map_err(|_| std::io::Error::other("无法初始化微信会话"))?
    );
    let worker_id = session_id.clone();
    let active = Arc::downgrade(&live);
    let (out, states) = mpsc::channel();
    let (pin, input) = mpsc::channel();
    let cli = Arc::new(Mutex::new(()));
    let guard = cli.clone();
    std::thread::Builder::new()
        .name("plan-weixin".into())
        .spawn(move || {
            let agent = ureq::Agent::config_builder()
                .https_only(true)
                .max_redirects(0)
                .timeout_connect(Some(Duration::from_secs(10)))
                .timeout_global(Some(Duration::from_secs(40)))
                .user_agent(concat!("Plan/", env!("CARGO_PKG_VERSION")))
                .build()
                .into();
            let worker = Worker {
                mode: worker_mode,
                session_id: worker_id,
                states: out,
                live: active,
                pin: input,
                cli: guard,
                agent,
            };
            if let Err(reason) =
                worker.run(database.map(plan::Access::new), push_path, reminder_path)
            {
                let _ = worker.show(State::Error(reason));
            }
        })?;
    Ok(Link {
        retrying: false,
        session_id,
        mode,
        live: Some(live),
        states,
        pin: Some(pin),
        cli,
    })
}

fn endpoint(input: &str) -> Result<String> {
    let url = Url::parse(input).map_err(|_| INVALID)?;
    let host = url.host_str().ok_or(INVALID)?;
    if url.scheme() != "https"
        || !(host == "ilinkai.weixin.qq.com" || host.ends_with(".ilinkai.weixin.qq.com"))
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
    {
        return Err(INVALID);
    }
    Ok(format!("https://{host}"))
}

fn field<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or(INVALID)
}

fn decode(
    result: std::result::Result<ureq::http::Response<ureq::Body>, ureq::Error>,
) -> Result<Value> {
    let mut response = result.map_err(|_| NETWORK)?;
    if !response.status().is_success() {
        return Err(NETWORK);
    }
    let data: Value = response
        .body_mut()
        .with_config()
        .limit(2 * 1024 * 1024)
        .read_json()
        .map_err(|_| INVALID)?;
    if !data.is_object() {
        return Err(INVALID);
    }
    for key in ["ret", "errcode"] {
        if let Some(code) = data.get(key) {
            match code.as_i64() {
                Some(0) => (),
                Some(-14) => return Err(EXPIRED),
                _ => return Err("微信服务拒绝了请求，请检查微信端的绑定状态。"),
            }
        }
    }
    Ok(data)
}

struct Account {
    base: String,
    token: String,
    owner: String,
    bot: String,
}

impl Worker {
    fn show(&self, state: State) -> Result<()> {
        self.states.send(state).map_err(|_| EXPIRED)?;
        self.mode.repaint();
        Ok(())
    }

    // Dropping Link disconnects this channel. Recheck it after every blocking operation.
    fn active(&self) -> Result<()> {
        match self.pin.try_recv() {
            Err(mpsc::TryRecvError::Empty) => Ok(()),
            _ => Err(EXPIRED),
        }
    }

    fn foreground(&self) -> Result<()> {
        if self.mode.background() {
            return Err(EXPIRED);
        }
        self.active()
    }

    fn sleep(&self, seconds: u64) -> Result<()> {
        match self.pin.recv_timeout(Duration::from_secs(seconds)) {
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(()),
            _ => Err(EXPIRED),
        }
    }

    fn post(&self, account: Option<&Account>, path: &str, body: Value) -> Result<Value> {
        self.active()?;
        Self::request(&self.agent, account, path, body)
    }

    fn request(
        agent: &ureq::Agent,
        account: Option<&Account>,
        path: &str,
        mut body: Value,
    ) -> Result<Value> {
        let base = account.map_or(HOST, |a| &a.base);
        let uin = getrandom::u32().map_err(|_| INVALID)?.to_string();
        let mut req = agent
            .post(format!("{base}/ilink/bot/{path}"))
            .header("iLink-App-Id", "bot")
            .header("iLink-App-ClientVersion", "196608")
            .header("AuthorizationType", "ilink_bot_token")
            .header("X-WECHAT-UIN", BASE64_STANDARD.encode(uin));
        if let Some(a) = account {
            req = req.header("Authorization", format!("Bearer {}", a.token));
            body["base_info"] = json!({"channel_version":VERSION,"bot_agent":concat!("Plan/",env!("CARGO_PKG_VERSION"))});
        }
        decode(req.send_json(body))
    }

    fn login(&self) -> Result<Account> {
        let qr = self.post(
            None,
            "get_bot_qrcode?bot_type=3",
            json!({"local_token_list":[]}),
        )?;
        let key = field(&qr, "qrcode")?;
        let content = field(&qr, "qrcode_img_content")?;
        let url = Url::parse(content).map_err(|_| INVALID)?;
        if url.origin().ascii_serialization() != "https://liteapp.weixin.qq.com"
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(INVALID);
        }
        self.show(State::Qr(content.to_owned()))?;
        let mut base = HOST.to_owned();
        let mut pin = None;
        let deadline = Instant::now() + Duration::from_secs(480);
        while Instant::now() < deadline {
            self.active()?;
            let mut req = self
                .agent
                .get(format!("{base}/ilink/bot/get_qrcode_status"))
                .header("iLink-App-Id", "bot")
                .header("iLink-App-ClientVersion", "196608")
                .query("qrcode", key);
            if let Some(code) = pin.take() {
                req = req.query("verify_code", code);
            }
            let status = match decode(req.call()) {
                Err(NETWORK) => {
                    self.sleep(2)?;
                    continue;
                }
                v => v?,
            };
            self.active()?;
            match field(&status, "status")? {
                "wait" => self.sleep(1)?,
                "scaned" => {
                    self.show(State::Scanned)?;
                    self.sleep(1)?;
                }
                "scaned_but_redirect" => {
                    base = endpoint(&format!("https://{}", field(&status, "redirect_host")?))?;
                    self.show(State::Scanned)?;
                }
                name if name.contains("need_verifycode") => {
                    self.show(State::Pin)?;
                    pin = Some(
                        self.pin
                            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                            .map_err(|_| EXPIRED)?,
                    );
                }
                "confirmed" => {
                    return Ok(Account {
                        base: endpoint(field(&status, "baseurl")?)?,
                        token: field(&status, "bot_token")?.to_owned(),
                        owner: field(&status, "ilink_user_id")?.to_owned(),
                        bot: field(&status, "ilink_bot_id")?.to_owned(),
                    });
                }
                "expired" | "verify_code_blocked" => return Err(EXPIRED),
                "binded_redirect" => return Err("该微信已经绑定，请先在微信端检查原有连接。"),
                _ => return Err(INVALID),
            }
        }
        Err(EXPIRED)
    }

    #[cfg(target_os = "linux")]
    fn start_push(
        &self,
        db: &std::path::Path,
        account: Arc<Account>,
        context: &Arc<Mutex<String>>,
        stamp: Option<std::time::SystemTime>,
    ) -> Result<()> {
        let server = push::Server::bind(db)
            .map_err(|_| "主动推送启动失败，请检查任务库目录权限或其他爽记窗口。")?;
        let link = self.live.clone();
        let session = Arc::downgrade(context);
        let agent = self.agent.clone();
        let states = self.states.clone();
        let mode = self.mode.clone();
        std::thread::Builder::new()
            .name("plan-push".into())
            .spawn(move || {
                let active =
                    || !mode.background() && link.strong_count() > 0 && session.strong_count() > 0;
                let result = server.run(active, |text| {
                    if chatgpt::login_stamp()? != stamp {
                        return Err("ChatGPT 登录状态已变化，请重新配对。");
                    }
                    let context = session.upgrade().ok_or(EXPIRED)?.lock().unwrap().clone();
                    let msg = Chat::message(&account, &context, text)?;
                    if !active() {
                        return Err(EXPIRED);
                    }
                    // iLink may omit zero-valued codes. decode rejects explicit errors.
                    Self::request(&agent, Some(&account), "sendmessage", msg)?;
                    Ok(())
                });
                if result.is_err() && active() {
                    let _ = states.send(State::Error("主动推送服务中断，请重新配对。"));
                    mode.repaint();
                }
            })
            .map_err(|_| "无法启动微信推送线程。")?;
        Ok(())
    }

    // Delivery is restricted to this paired chat and to claimed reminder records.
    // It does not enable the general-purpose push socket or desktop edits.
    fn start_reminders(
        &self,
        db: PathBuf,
        account: Arc<Account>,
        context: &Arc<Mutex<String>>,
        stamp: Option<std::time::SystemTime>,
    ) -> Result<()> {
        let session = Arc::downgrade(context);
        let link = self.live.clone();
        let agent = self.agent.clone();
        let id = self.session_id.clone();
        let mode = self.mode.clone();
        std::thread::Builder::new()
            .name("plan-wx-alerts".into())
            .spawn(move || {
                let active = || link.strong_count() > 0 && session.strong_count() > 0;
                let mut database = None;
                while active() {
                    let mut deliver = || -> anyhow::Result<()> {
                        let conn = match &mut database {
                            Some(c) => c,
                            None => database.insert(crate::reminders::open(&db)?),
                        };
                        crate::reminders::deliver(
                            conn,
                            crate::reminders::Channel::Wechat(&id, mode.background()),
                            chrono::Local::now().timestamp(),
                            |heading, body| {
                                anyhow::ensure!(
                                    active()
                                        && chatgpt::login_stamp().map_err(anyhow::Error::msg)?
                                            == stamp,
                                    "微信配对已失效"
                                );
                                let context = session
                                    .upgrade()
                                    .ok_or_else(|| anyhow::anyhow!(EXPIRED))?
                                    .lock()
                                    .unwrap()
                                    .clone();
                                let msg = Chat::message(
                                    &account,
                                    &context,
                                    &format!("{heading}\n{body}"),
                                )
                                .map_err(anyhow::Error::msg)?;
                                anyhow::ensure!(active(), "微信连接已断开");
                                Self::request(&agent, Some(&account), "sendmessage", msg)
                                    .map_err(anyhow::Error::msg)?;
                                Ok(())
                            },
                        )
                    };
                    if let Err(e) = deliver() {
                        eprintln!("微信提醒发送失败 · {e}");
                        database = None;
                        mode.repaint();
                    }
                    std::thread::sleep(Duration::from_secs(2));
                }
                // Revoke only this pairing. A newly paired window may already
                // have replaced the recipient while this thread was stopping.
                if let Some(mut db) = database
                    && let Err(e) = crate::reminders::clear_pairing(&mut db, &id)
                {
                    eprintln!("清理旧微信提醒状态失败 · {e}");
                }
            })
            .map_err(|_| "无法启动微信提醒线程。")?;
        Ok(())
    }

    fn run(
        &self,
        mut access: Option<plan::Access>,
        push_path: Option<PathBuf>,
        reminder_path: Option<PathBuf>,
    ) -> Result<()> {
        let stamp = {
            let _guard = self.cli.lock().unwrap();
            chatgpt::check_login(|| self.active())?;
            chatgpt::login_stamp()?
        };
        let mut conversation = chatgpt::Conversation::default();
        let account = Arc::new(self.login()?);
        let mut chat = Chat::new()?;
        chat.plan_enabled = access.is_some();
        chat.push_enabled = push_path.is_some();
        self.show(State::Pair {
            code: chat.code.clone(),
            attempts: 0,
        })?;
        let mut cursor = String::new();
        let mut failures = 0;
        loop {
            self.active()?;
            chat.check_timeout()?;
            let start = Instant::now();
            let result = self.post(
                Some(&account),
                "getupdates",
                json!({"get_updates_buf":cursor}),
            );
            self.active()?;
            let update = match result {
                Err(NETWORK) if failures < 5 => {
                    if chat.context.is_some() {
                        self.show(State::Retrying)?;
                    }
                    failures += 1;
                    self.sleep(1 << failures)?;
                    continue;
                }
                value => value?,
            };
            if failures > 0 && chat.context.is_some() {
                self.show(State::Online)?;
            }
            failures = 0;
            if let Some(next) = update["get_updates_buf"].as_str().filter(|s| !s.is_empty()) {
                cursor = next.to_owned();
            }
            for msg in update["msgs"].as_array().into_iter().flatten() {
                self.active()?;
                if self.mode.background() {
                    // The account may revoke the pairing even while the UI is closed.
                    access = None;
                    conversation.clear();
                    if msg["item_list"][0]["text_item"]["text"]
                        .as_str()
                        .map(str::trim)
                        != Some("断开连接")
                    {
                        continue;
                    }
                }
                let paired = chat.context.is_some();
                let previous_attempts = chat.attempts;
                let mut disconnect = false;
                let mut confirming = false;
                let reply = chat.handle(&account, msg, |input| match input.trim() {
                    "新对话" | "清空上下文" => {
                        if let Some(db) = access.as_mut() {
                            db.clear();
                        }
                        conversation.clear();
                        Ok("已清空这次微信对话的上下文。".to_owned())
                    }
                    "帮助" | "爽记帮助" | "Plan帮助" => {
                        Ok(chat_help(access.is_some(), push_path.is_some()))
                    }
                    "断开连接" => {
                        disconnect = true;
                        Ok("已断开。再次连接请到电脑上的爽记扫码。".into())
                    }
                    _ => {
                        self.show(State::Thinking)?;
                        self.foreground()?;
                        if chatgpt::login_stamp()? != stamp {
                            return Err("ChatGPT 登录状态已变化，请重新配对。");
                        }
                        if let Some(db) = access.as_mut() {
                            self.foreground()?;
                            if let Some(reply) = db.control(input) {
                                confirming = input.trim().starts_with("确认");
                                return Ok(reply);
                            }
                            if let Some(reply) = db.shortcut(input) {
                                return Ok(reply);
                            }
                        }
                        let result = {
                            let _guard = self.cli.lock().unwrap();
                            chatgpt::check_login(|| self.foreground())?;
                            conversation.ask(
                                input,
                                access.as_ref().map(plan::Access::references),
                                || self.foreground(),
                            )
                        };
                        self.foreground()?;
                        if chatgpt::login_stamp()? != stamp {
                            return Err("ChatGPT 登录状态已变化，请重新配对。");
                        }
                        match (result, access.as_mut()) {
                            (Err(reason), _) => Ok(reason.into()),
                            (Ok(intent), None) => Ok(intent.text),
                            (Ok(intent), Some(db)) => Ok(db.execute(intent).unwrap_or_else(|_| {
                                "爽记操作失败，请检查任务编号或数据库，未执行修改。".into()
                            })),
                        }
                    }
                });
                if self.mode.background() && !disconnect {
                    access = None;
                    conversation.clear();
                    continue;
                }
                let reply = reply?;
                if chat.attempts != previous_attempts {
                    self.show(State::Pair {
                        code: chat.code.clone(),
                        attempts: chat.attempts,
                    })?;
                }
                if let Some(reply) = reply {
                    if disconnect {
                        chat.context = None;
                    }
                    if !disconnect && self.mode.background() {
                        continue;
                    }
                    if let Err(reason) = self.post(Some(&account), "sendmessage", reply) {
                        return Err(if confirming {
                            "确认回执发送失败，请先在爽记核对结果，不要重复提交。"
                        } else {
                            reason
                        });
                    }
                    if disconnect {
                        self.show(State::Offline)?;
                        return Ok(());
                    }
                    #[cfg(target_os = "linux")]
                    if !paired && let Some(db) = &push_path {
                        self.start_push(
                            db,
                            account.clone(),
                            chat.context.as_ref().unwrap(),
                            stamp,
                        )?;
                    }
                    if !paired && let Some(db) = &reminder_path {
                        self.start_reminders(
                            db.clone(),
                            account.clone(),
                            chat.context.as_ref().unwrap(),
                            stamp,
                        )?;
                    }
                    self.show(State::Online)?;
                    if !paired {
                        // The rest of this batch was already waiting before pairing.
                        break;
                    }
                }
            }
            if start.elapsed() < Duration::from_secs(1) {
                self.sleep(1)?;
            }
        }
    }
}

fn chat_help(enabled: bool, push: bool) -> String {
    let scope = if enabled {
        plan::HELP
    } else {
        "未开启微信查询和修改任务、备忘录的权限。重新连接时可勾选「允许操作爽记」。"
    };
    let reminder = if push {
        "\n已允许本机通过爽记向此私聊主动推送，断开后停止。"
    } else {
        ""
    };
    format!("{scope}{reminder}\n发送「新对话」清空上下文，发送「断开连接」结束会话。")
}
struct Chat {
    plan_enabled: bool,
    push_enabled: bool,
    code: String,
    deadline: Instant,
    attempts: u8,
    context: Option<Arc<Mutex<String>>>,
    since_ms: i64,
    seen: VecDeque<String>,
}

impl Chat {
    fn new() -> Result<Self> {
        Ok(Self {
            plan_enabled: false,
            push_enabled: false,
            code: format!("{:06}", getrandom::u32().map_err(|_| INVALID)? % 1_000_000),
            deadline: Instant::now() + Duration::from_secs(180),
            attempts: 0,
            context: None,
            since_ms: chrono::Utc::now().timestamp_millis(),
            seen: VecDeque::new(),
        })
    }

    fn check_timeout(&self) -> Result<()> {
        if self.context.is_none() && Instant::now() >= self.deadline {
            Err("配对码已过期，请重新连接。")
        } else {
            Ok(())
        }
    }

    fn handle(
        &mut self,
        account: &Account,
        msg: &Value,
        ask: impl FnOnce(&str) -> Result<String>,
    ) -> Result<Option<Value>> {
        self.check_timeout()?;
        let Some(created) = msg["create_time_ms"].as_i64() else {
            return Ok(None);
        };
        let age = chrono::Utc::now()
            .timestamp_millis()
            .saturating_sub(created);
        if created < self.since_ms
            || !(-30_000..=180_000).contains(&age)
            || msg["message_type"] != 1
            || msg["from_user_id"] != account.owner
            || msg["to_user_id"] != account.bot
            || !(msg["group_id"].is_null() || msg["group_id"] == "")
            || !(msg["message_state"].is_null() || msg["message_state"] == 2)
        {
            return Ok(None);
        }
        let Some(context) = msg["context_token"].as_str().filter(|s| !s.is_empty()) else {
            return Ok(None);
        };
        let Some(id) = msg["message_id"]
            .as_u64()
            .map(|n| n.to_string())
            .or_else(|| {
                msg["message_id"]
                    .as_str()
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned)
            })
        else {
            return Ok(None);
        };
        let Some(item) = msg["item_list"]
            .as_array()
            .and_then(|v| v.first())
            .filter(|i| i["type"] == 1)
        else {
            return Ok(None);
        };
        let Some(input) = item["text_item"]["text"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
        else {
            return Ok(None);
        };
        if self.seen.contains(&id) {
            return Ok(None);
        }
        if self.seen.len() >= 256 {
            self.seen.pop_front();
        }
        self.seen.push_back(id);
        let text = if self.context.is_none() {
            if input.trim() != self.code {
                if input.trim().len() != 6 || !input.trim().bytes().all(|b| b.is_ascii_digit()) {
                    return Ok(None);
                }
                self.attempts += 1;
                if self.attempts >= 5 {
                    return Err("配对失败次数过多，请重新连接。");
                }
                return Ok(None);
            }

            self.since_ms = chrono::Utc::now().timestamp_millis().max(created);
            self.code.clear();
            format!(
                "已连接电脑上的 ChatGPT。\n{}",
                chat_help(self.plan_enabled, self.push_enabled)
            )
        } else {
            ask(input)?
        };
        if let Some(last) = &self.context {
            *last.lock().unwrap() = context.to_owned();
        } else {
            self.context = Some(Arc::new(Mutex::new(context.to_owned())));
        }
        Self::message(account, context, &text).map(Some)
    }

    fn message(account: &Account, context: &str, text: &str) -> Result<Value> {
        let client = format!("plan-{:016x}", getrandom::u64().map_err(|_| INVALID)?);
        Ok(
            json!({"msg":{"from_user_id":"","to_user_id":account.owner,"client_id":client,
            "message_type":2,"message_state":2,"context_token":context,
            "item_list":[{"type":1,"text_item":{"text":text}}]}}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reminder_only_mode_revokes_chat_and_reports_connectivity() {
        let mode = Arc::new(Mode {
            context: Mutex::new(Some(Context::default())),
            reminder_only: false.into(),
        });
        let live = Arc::new(());
        let (states, inbox) = mpsc::channel();
        let (pin, receive) = mpsc::channel();
        let mut link = Link {
            session_id: "test".into(),
            mode: mode.clone(),
            retrying: false,
            states: inbox,
            live: Some(live.clone()),
            pin: Some(pin),
            cli: Arc::new(Mutex::new(())),
        };
        let worker = Worker {
            mode: mode.clone(),
            session_id: "test".into(),
            states: states.clone(),
            live: Arc::downgrade(&live),
            pin: receive,
            agent: ureq::Agent::new_with_defaults(),
            cli: link.cli.clone(),
        };
        assert!(worker.foreground().is_ok());
        link.background(false);
        assert!(worker.active().is_ok());
        assert!(worker.foreground().is_err());
        assert!(mode.context.lock().unwrap().is_none());
        states.send(State::Retrying).unwrap();
        assert_eq!(link.background_state(), Some(crate::links::Kind::Retrying));
        states.send(State::Online).unwrap();
        assert_eq!(link.background_state(), Some(crate::links::Kind::Reminder));
        states.send(State::Offline).unwrap();
        assert_eq!(link.background_state(), None);
        drop(link);
        assert!(worker.active().is_err());
    }

    #[test]
    #[ignore = "Requests one anonymous QR from Weixin without scanning it"]
    fn anonymous_qr() {
        let session = start(Context::default(), None, None, None).unwrap();
        match session
            .states
            .recv_timeout(Duration::from_secs(50))
            .unwrap()
        {
            State::Qr(data) => {
                let url = Url::parse(&data).expect("expected a QR URL");
                assert_eq!(url.host_str(), Some("liteapp.weixin.qq.com"));
                assert!(qrcode::QrCode::new(data).is_ok());
            }
            State::Error(e) => panic!("{e}"),
            _ => panic!("unexpected binding state"),
        }
    }
    fn account() -> Account {
        Account {
            base: HOST.into(),
            token: "test".into(),
            owner: "me".into(),
            bot: "plan".into(),
        }
    }

    fn msg(id: u64, text: &str) -> Value {
        json!({"message_id":id,"message_type":1,"message_state":2,"context_token":"context",
            "create_time_ms":chrono::Utc::now().timestamp_millis(),"from_user_id":"me","to_user_id":"plan",
            "item_list":[{"type":1,"text_item":{"text":text}}]})
    }

    #[test]
    fn weixin_accepts_omitted_success_codes_but_not_errors_or_empty_bodies() {
        let response = |body: &str| {
            decode(Ok(ureq::http::Response::new(
                ureq::Body::builder().data(body),
            )))
        };
        assert!(response(r#"{"message_id":"1234"}"#).is_ok());
        assert!(response(r#"{"ret":0}"#).is_ok());
        assert_eq!(response(r#"{"ret":-14}"#), Err(EXPIRED));
        assert!(response(r#"{"ret":0,"errcode":-1}"#).is_err());
        assert!(response(r#"{"ret":"0"}"#).is_err());
        assert!(response("").is_err());
    }

    #[test]
    fn trusted_api_only() {
        assert_eq!(endpoint(HOST), Ok(HOST.into()));
        for url in [
            "http://ilinkai.weixin.qq.com",
            "https://evil.example",
            "https://ilinkai.weixin.qq.com.example",
            "https://unrelated.weixin.qq.com",
            "https://name@ilinkai.weixin.qq.com",
            "https://ilinkai.weixin.qq.com:9090",
            "https://ilinkai.weixin.qq.com/path",
        ] {
            assert!(endpoint(url).is_err(), "{url}");
        }
    }

    #[test]
    fn pairing_and_replay_guards() {
        let mut session = Chat::new().unwrap();
        let account = account();
        let reject = |_: &str| -> Result<String> { panic!("unexpected model call") };
        let start = msg(1, &session.code);
        for (key, value) in [
            ("message_type", json!(2)),
            ("message_state", json!(1)),
            ("group_id", json!("group")),
            ("from_user_id", json!("other")),
            ("to_user_id", json!("other")),
            ("context_token", json!("")),
            ("create_time_ms", json!(session.since_ms - 1)),
            ("message_id", Value::Null),
            ("item_list", json!([])),
        ] {
            let mut bad = start.clone();
            bad[key] = value;
            assert!(
                session.handle(&account, &bad, reject).unwrap().is_none(),
                "{key}"
            );
            assert!(session.context.is_none());
        }
        assert!(
            session
                .handle(&account, &msg(2, "今天"), reject)
                .unwrap()
                .is_none()
        );
        let reply = session.handle(&account, &start, reject).unwrap().unwrap();
        assert!(session.context.is_some());
        assert_eq!(reply["msg"]["to_user_id"], "me");
        assert_eq!(reply["msg"]["context_token"], "context");
        assert!(session.handle(&account, &start, reject).unwrap().is_none());
        let mut stale = msg(3, "今天");
        stale["create_time_ms"] = json!(session.since_ms - 1);
        assert!(session.handle(&account, &stale, reject).unwrap().is_none());
        let mut stranger = msg(4, "今天");
        stranger["from_user_id"] = json!("other");
        assert!(
            session
                .handle(&account, &stranger, reject)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn timeout_or_five_wrong_codes_stop_pairing() {
        let mut chat = Chat::new().unwrap();
        chat.code = "123456".into();
        for id in 1..5 {
            assert!(
                chat.handle(&account(), &msg(id, "000000"), |_| unreachable!())
                    .unwrap()
                    .is_none()
            );
        }
        assert!(
            chat.handle(&account(), &msg(5, "000000"), |_| unreachable!())
                .is_err()
        );
        chat.deadline = Instant::now();
        assert!(chat.check_timeout().is_err());
    }

    #[test]
    fn paired_chat_forwards_only_user_text_and_context() {
        let account = account();
        let mut chat = Chat::new().unwrap();
        let start = msg(1, &chat.code);
        chat.handle(&account, &start, |_| panic!("pairing is local"))
            .unwrap();
        let question = msg(2, "你好");
        let reply = chat
            .handle(&account, &question, |input| {
                assert_eq!(input, "你好");
                Ok("你好呀".into())
            })
            .unwrap()
            .unwrap();
        assert_eq!(reply["msg"]["item_list"][0]["text_item"]["text"], "你好呀");
        assert_eq!(reply["msg"]["context_token"], "context");
        assert_eq!(reply["msg"]["to_user_id"], "me");
        assert!(
            chat.handle(&account, &question, |_| panic!("replay"))
                .unwrap()
                .is_none()
        );
    }
}
