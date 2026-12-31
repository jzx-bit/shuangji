// Linux only. The socket is confined to the user's private database directory.
// The caller supplies text, never a WeChat recipient, URL or session credential.
use anyhow::{Context, Result, ensure};
use rmcp::schemars;
use rusqlite::Connection;
use std::{
    fs::{self, File},
    io::{Read, Write},
    net::Shutdown,
    os::unix::{
        fs::{FileTypeExt, MetadataExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(serde::Deserialize, serde::Serialize, rmcp::schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Message {
    /// Plain text for the paired owner's private chat, 1–1600 characters.
    pub text: String,
    /// Unique non-sensitive delivery key. Reuse for the same delivery only.
    pub request_id: String,
}

const OFFLINE: &str = "爽记未开启主动推送。请打开微信面板，勾选允许本机推送并重新配对。";
const UNKNOWN: &str = "微信发送结果未知，请先核对私聊，勿换编号重复发送。";
const MAX_BYTES: u64 = 12_000;

fn endpoint(database: &Path) -> Result<PathBuf> {
    let path = database.canonicalize()?;
    let dir = fs::metadata(path.parent().unwrap())?;
    ensure!(
        dir.uid() == fs::metadata("/proc/self")?.uid() && dir.mode() & 0o077 == 0,
        "主动推送要求任务库目录仅当前用户可访问（权限 700）"
    );
    Ok(PathBuf::from(format!(
        "{}.push.sock",
        path.to_str().context("任务库路径须为 UTF-8")?
    )))
}

impl Message {
    fn validate(&self) -> Result<()> {
        ensure!(
            !self.text.trim().is_empty()
                && self.text.chars().count() <= 1600
                && !self.text.contains('\0'),
            "消息须为 1 至 1600 个字符"
        );
        ensure!(
            (1..=96).contains(&self.request_id.len())
                && self
                    .request_id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b".:_-".contains(&c)),
            "请求编号须为 1 至 96 个英文字母、数字或 .:_-"
        );
        Ok(())
    }

    pub fn send(&self, database: &Path) -> Result<serde_json::Value> {
        self.validate()?;
        let mut socket = UnixStream::connect(endpoint(database)?).context(OFFLINE)?;
        socket.set_write_timeout(Some(Duration::from_secs(3)))?;
        socket.set_read_timeout(Some(Duration::from_secs(50)))?;
        socket.write_all(&serde_json::to_vec(self)?)?;
        socket.shutdown(Shutdown::Write)?;
        let mut reply = String::new();
        socket
            .take(1024)
            .read_to_string(&mut reply)
            .context(UNKNOWN)?;
        let result: std::result::Result<(), String> =
            serde_json::from_str(&reply).context(UNKNOWN)?;
        result.map_err(anyhow::Error::msg)?;
        Ok(serde_json::json!({"accepted":true,"request_id":self.request_id}))
    }
}

pub(super) struct Server {
    listener: UnixListener,
    path: PathBuf,
    _lock: File,
    receipts: Connection,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

impl Server {
    pub fn bind(database: &Path) -> Result<Self> {
        let path = endpoint(database)?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path.with_extension("lock"))?;
        lock.try_lock().context("已有爽记窗口开启主动推送")?;
        if let Ok(meta) = path.symlink_metadata() {
            ensure!(meta.file_type().is_socket(), "推送路径被其他文件占用");
            fs::remove_file(&path)?;
        }
        let receipts = Connection::open(path.with_extension("db"))?;
        receipts.execute_batch("CREATE TABLE IF NOT EXISTS push_attempts(id TEXT PRIMARY KEY)")?;
        let listener = UnixListener::bind(&path)?;
        listener.set_nonblocking(true)?;
        Ok(Self {
            listener,
            path,
            _lock: lock,
            receipts,
        })
    }

    fn deliver(
        &self,
        input: &mut UnixStream,
        send: impl FnOnce(&str) -> super::Result<()>,
    ) -> Result<()> {
        input.set_read_timeout(Some(Duration::from_secs(2)))?;
        let mut data = Vec::new();
        input.take(MAX_BYTES + 1).read_to_end(&mut data)?;
        ensure!(data.len() as u64 <= MAX_BYTES, "消息过大");
        let msg: Message = serde_json::from_slice(&data).context("推送参数无效")?;
        msg.validate()?;
        // A timeout can still mean acceptance. Never repeat an attempted request.
        let n = self.receipts.execute(
            "INSERT INTO push_attempts(id) VALUES (?) ON CONFLICT(id) DO NOTHING",
            [&msg.request_id],
        )?;
        ensure!(n == 1, "该请求编号已尝试发送，请核对微信，不重复发送。");
        send(&msg.text).map_err(anyhow::Error::msg)
    }

    pub fn run(
        &self,
        active: impl Fn() -> bool,
        send: impl Fn(&str) -> super::Result<()>,
    ) -> Result<()> {
        while active() {
            match self.listener.accept() {
                Ok((mut stream, _)) => {
                    let result = self.deliver(&mut stream, &send).map_err(|e| e.to_string());
                    let _ = serde_json::to_writer(&mut stream, &result);
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(200))
                }
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    fn db() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let path = dir.path().join("plan.db");
        File::create_new(&path).unwrap();
        (dir, path)
    }

    #[test]
    fn private_endpoint_and_owner_only() {
        let (dir, path) = db();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
        assert!(Server::bind(&path).is_err());
        assert!(
            serde_json::from_str::<Message>(
                r#"{"request_id":"a","text":"hello","to_user_id":"other"}"#
            )
            .is_err()
        );
        for (key, text) in [
            ("", "ok"),
            ("bad key", "ok"),
            ("ok", "   "),
            ("ok", &"中".repeat(1601)),
        ] {
            assert!(
                Message {
                    request_id: key.into(),
                    text: text.into()
                }
                .validate()
                .is_err()
            );
        }
    }

    #[test]
    fn one_attempt_even_on_timeout_or_restart() {
        let (_dir, path) = db();
        let msg = Message {
            request_id: "test-1".into(),
            text: "今日进展\n已完成".into(),
        };
        assert!(msg.send(&path).is_err());
        for round in 0..2 {
            let server = Server::bind(&path).unwrap();
            assert!(Server::bind(&path).is_err());
            let live = Arc::new(AtomicBool::new(true));
            let active = live.clone();
            let worker = std::thread::spawn(move || {
                let count = std::cell::Cell::new(0);
                server
                    .run(
                        || active.load(Ordering::Acquire),
                        |text| {
                            count.set(count.get() + 1);
                            if text == "超时" {
                                return Err("结果未知");
                            }
                            assert_eq!(text, "今日进展\n已完成");
                            Ok(())
                        },
                    )
                    .unwrap();
                count.get()
            });
            assert_eq!(msg.send(&path).is_ok(), round == 0);
            let failed = Message {
                request_id: "test-2".into(),
                text: "超时".into(),
            };
            assert!(failed.send(&path).is_err());
            assert!(
                failed
                    .send(&path)
                    .unwrap_err()
                    .to_string()
                    .contains("不重复")
            );
            live.store(false, Ordering::Release);
            assert_eq!(worker.join().unwrap(), if round == 0 { 2 } else { 0 });
            assert!(msg.send(&path).is_err());
        }
    }
}
