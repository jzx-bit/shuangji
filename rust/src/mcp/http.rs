//! An opt-in, per-window Streamable HTTP listener for native, on-device clients.
use super::PlanServer;
use anyhow::{Context as _, Result, ensure};
use axum::{
    Router,
    body::{self, Body},
    extract::{Request, State},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::Response,
};
use base64::{Engine as _, prelude::BASE64_URL_SAFE_NO_PAD};
use eframe::egui::Context;
use rmcp::transport::{
    StreamableHttpServerConfig, StreamableHttpService,
    streamable_http_server::session::never::NeverSessionManager,
};
use std::{
    net::{Ipv4Addr, SocketAddrV4},
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{self, Receiver},
    },
    time::Duration,
};
use subtle::ConstantTimeEq;
use tokio::sync::oneshot;

pub(crate) const DEFAULT_PORT: u16 = 37129;
const REQUEST_LIMIT: usize = 4 * 1024 * 1024;
const READ_TOOLS: &[&str] = &[
    "list_projects",
    "list_tasks",
    "get_task",
    "list_memos",
    "get_memo",
    "list_labels",
    "list_habits",
    "get_habit",
    "get_focus",
    "list_focus_sessions",
    "get_notification_settings",
    "list_reminders",
    "list_notifications",
    "get_schedule",
    "get_task_summary",
    "search_all",
];
const WRITE_TOOLS: &[&str] = &[
    "create_task",
    "update_task",
    "set_task_completed",
    "delete_task",
    "batch_update_tasks",
    "reorder_tasks",
    "create_memo",
    "update_memo",
    "append_memo",
    "delete_memo",
    "create_project",
    "rename_project",
    "configure_project_statuses",
    "create_habit",
    "update_habit",
    "set_habit_checkin",
    "start_focus",
    "control_focus",
    "update_notification",
];

struct Access {
    host: String,
    key: Arc<str>,
    in_flight: tokio::sync::Semaphore,
}

async fn authorize(
    State(access): State<Arc<Access>>,
    req: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let headers = req.headers();
    if headers.contains_key(header::ORIGIN)
        || headers.get(header::HOST).map(|v| v.as_bytes()) != Some(access.host.as_bytes())
    {
        return Err(StatusCode::FORBIDDEN);
    }
    let secret = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.as_bytes().strip_prefix(b"Bearer "))
        .ok_or(StatusCode::UNAUTHORIZED)?;
    if !bool::from(secret.ct_eq(access.key.as_bytes())) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let _permit = access
        .in_flight
        .try_acquire()
        .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
    let (mut parts, body) = req.into_parts();
    parts.headers.remove(header::AUTHORIZATION);
    let bytes = tokio::time::timeout(Duration::from_secs(10), body::to_bytes(body, REQUEST_LIMIT))
        .await
        .map_err(|_| StatusCode::REQUEST_TIMEOUT)?
        .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
    let mut response = next
        .run(Request::from_parts(parts, Body::from(bytes)))
        .await;
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    Ok(response)
}

pub(crate) struct Endpoint {
    pub url: String,
    pub token: Arc<str>,
    pub writable: bool,
}

pub(crate) enum Event {
    Listening(Endpoint),
    Stopped(Result<(), String>),
}

pub(crate) struct Listener {
    pub events: Receiver<Event>,
    stop: Option<oneshot::Sender<()>>,
}

impl Listener {
    pub fn launch(ctx: &Context, db: PathBuf, port: u16, writable: bool) -> Result<Self> {
        ensure!(port >= 1024, "端口请填写 1024 到 65535");
        let (tx, events) = mpsc::channel();
        let (stop, shutdown) = oneshot::channel();
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("plan-local-http".into())
            .spawn(move || {
                let run = || -> Result<()> {
                    let rt = tokio::runtime::Builder::new_current_thread()
                        .max_blocking_threads(4)
                        .enable_all()
                        .build()?;
                    rt.block_on(serve(&db, port, writable, shutdown, |endpoint| {
                        if tx.send(Event::Listening(endpoint)).is_ok() {
                            ctx.request_repaint();
                        }
                    }))
                };
                let result = run().map_err(|e| format!("{e:#}"));
                let _ = tx.send(Event::Stopped(result));
                ctx.request_repaint();
            })?;
        Ok(Self {
            events,
            stop: Some(stop),
        })
    }
    pub fn stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop();
    }
}

fn server(db: &Path, writable: bool) -> Result<PlanServer> {
    let mut tools = PlanServer::tool_router();
    // Explicit list: the local WeChat push tool is stdio-only.
    tools.map.retain(|name, _| {
        READ_TOOLS.contains(&name.as_ref()) || writable && WRITE_TOOLS.contains(&name.as_ref())
    });
    PlanServer::open(db, tools)
}

async fn serve(
    db: &Path,
    port: u16,
    writable: bool,
    stop: oneshot::Receiver<()>,
    started: impl FnOnce(Endpoint),
) -> Result<()> {
    let socket = tokio::net::TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port))
        .await
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::AddrInUse => {
                anyhow::anyhow!("端口 {port} 已被占用，请更换端口或检查其他爽记窗口。")
            }
            _ => anyhow::anyhow!("无法在本机监听 · {e}"),
        })?;
    let addr = socket.local_addr()?;
    let host = addr.to_string();
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| anyhow::anyhow!("无法生成本次连接的访问密钥"))?;
    let token: Arc<str> = BASE64_URL_SAFE_NO_PAD.encode(bytes).into();
    let access = Arc::new(Access {
        host: host.clone(),
        key: token.clone(),
        in_flight: tokio::sync::Semaphore::new(8),
    });
    let handler = server(db, writable)?;
    let service = StreamableHttpService::new(
        move || Ok(handler.clone()),
        Arc::new(NeverSessionManager::default()),
        StreamableHttpServerConfig::default()
            .with_stateful_mode(false)
            .with_json_response(true)
            .with_allowed_hosts(["127.0.0.1".to_owned()]),
    );
    let router = Router::new()
        .route_service("/mcp", service)
        .layer(middleware::from_fn_with_state(access, authorize));
    // Other windows can report the port, but the key never leaves this instance's memory.
    let _signal = crate::links::register(db, crate::links::Kind::Http(addr.port()))
        .inspect_err(|e| eprintln!("无法向其他窗口报告 HTTP 状态 · {e}"));
    started(Endpoint {
        url: format!("http://{host}/mcp"),
        token,
        writable,
    });
    tokio::select! {
        result=axum::serve(socket,router)=>result.context("MCP 本机服务意外中断"),
        _=stop=>Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn exercise(endpoint: Endpoint) -> Result<()> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(5)))
            .build()
            .into();
        let post = || {
            agent
                .post(&endpoint.url)
                .header("Accept", "application/json, text/event-stream")
        };
        let authorized = || post().header("Authorization", format!("Bearer {}", endpoint.token));
        let list = json!({"jsonrpc":"2.0","id":1,"method":"tools/list"});
        assert!(endpoint.url.starts_with("http://127.0.0.1:"));
        assert_eq!(post().send_json(&list)?.status(), 401);
        assert_eq!(
            post()
                .header("Authorization", "Bearer wrong")
                .send_json(&list)?
                .status(),
            401
        );
        assert_eq!(
            authorized()
                .header("Origin", "https://example.invalid")
                .send_json(&list)?
                .status(),
            403
        );
        assert_eq!(
            authorized()
                .header("Host", "example.invalid")
                .send_json(&list)?
                .status(),
            403
        );
        let init = json!({"jsonrpc":"2.0","id":2,"method":"initialize","params":{
            "protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}});
        let mut response = authorized().send_json(&init)?;
        assert_eq!(response.status(), 200);
        assert_eq!(response.headers()["cache-control"], "no-store");
        assert_eq!(
            response.body_mut().read_json::<Value>()?["result"]["serverInfo"]["name"],
            "plan"
        );
        let body = authorized()
            .send_json(&list)?
            .body_mut()
            .read_json::<Value>()?;
        let tools = body["result"]["tools"].as_array().unwrap();
        for name in READ_TOOLS {
            assert!(tools.iter().any(|t| t["name"] == *name), "missing {name}");
        }
        for name in WRITE_TOOLS {
            assert_eq!(
                tools.iter().any(|t| t["name"] == *name),
                endpoint.writable,
                "{name}"
            );
        }
        assert_eq!(
            tools.len(),
            READ_TOOLS.len()
                + if endpoint.writable {
                    WRITE_TOOLS.len()
                } else {
                    0
                }
        );
        assert!(!tools.iter().any(|t| t["name"] == "send_wechat"));
        let call = |name: &str, args: Value| -> Result<Value> {
            let req = json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":name,"arguments":args}});
            Ok(authorized().send_json(&req)?.body_mut().read_json()?)
        };
        assert!(call("list_tasks", json!({}))?["result"].is_object());
        assert!(call("send_wechat", json!({}))?["error"].is_object());
        let create = call("create_task", json!({"title":"HTTP smoke"}))?;
        if endpoint.writable {
            assert!(create["result"]["structuredContent"]["task"]["id"].is_string());
        } else {
            assert!(create["error"].is_object());
        }
        Ok(())
    }

    #[tokio::test]
    async fn local_http_permissions_and_shutdown() -> Result<()> {
        let profile = tempfile::tempdir()?;
        let db = profile.path().join("tasks.db");
        for writable in [false, true] {
            let (tx, rx) = oneshot::channel();
            let (stop, shutdown) = oneshot::channel();
            let path = db.clone();
            let task = tokio::spawn(async move {
                serve(&path, 0, writable, shutdown, |ep| {
                    let _ = tx.send(ep);
                })
                .await
            });
            let endpoint = rx.await?;
            tokio::task::spawn_blocking(move || exercise(endpoint)).await??;
            stop.send(()).unwrap();
            task.await??;
        }
        assert!(
            db.with_added_extension("sessions")
                .read_dir()?
                .next()
                .is_none()
        );
        Ok(())
    }
}
