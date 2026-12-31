use super::*;
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{Command, Stdio},
    thread,
};

const UNAVAILABLE: &str = "未找到已登录的 ChatGPT。请在电脑上打开 ChatGPT 并确认 Codex 已登录。";
const FAILED: &str = "ChatGPT 暂未返回答案。请检查电脑网络、登录和额度，再发一次。";
const TIMEOUT: &str = "等待 ChatGPT 超时，请稍后重试或缩短问题。";
const TIME_LIMIT: Duration = Duration::from_secs(120);
const MAX_HISTORY: usize = 6;
const MAX_REPLY: usize = 1600;

pub(crate) fn command() -> Command {
    let bundled = "/usr/lib/chatgpt/resources/codex";
    let mut cmd = Command::new(
        if cfg!(target_os = "linux") && std::path::Path::new(bundled).is_file() {
            bundled
        } else {
            "codex"
        },
    );
    for name in [
        "OPENAI_API_KEY",
        "CODEX_API_KEY",
        "OPENAI_BASE_URL",
        "CODEX_THREAD_ID",
    ] {
        cmd.env_remove(name);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd
}

// Only inspect the modification time. Authentication stays inside the signed-in CLI.
pub(super) fn login_stamp() -> Result<Option<std::time::SystemTime>> {
    let home = std::env::var_os("CODEX_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                .map(|p| std::path::PathBuf::from(p).join(".codex"))
        })
        .ok_or(UNAVAILABLE)?;
    match std::fs::metadata(home.join("auth.json")) {
        Ok(file) => file.modified().map(Some).map_err(|_| UNAVAILABLE),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(UNAVAILABLE),
    }
}

pub(crate) fn wait(
    child: &mut std::process::Child,
    limit: Duration,
    active: impl Fn() -> Result<()>,
) -> Result<()> {
    let deadline = Instant::now() + limit;
    let reason = loop {
        if let Err(reason) = active() {
            break reason;
        }
        if Instant::now() >= deadline {
            break TIMEOUT;
        }
        match child.try_wait() {
            Ok(None) => thread::sleep(Duration::from_millis(60)),
            Ok(Some(status)) => {
                return if status.success() {
                    Ok(())
                } else {
                    Err(FAILED)
                };
            }
            Err(_) => break FAILED,
        }
    };
    let _ = child.kill();
    let _ = child.wait();
    Err(reason)
}

pub(crate) fn check_login(active: impl Fn() -> Result<()>) -> Result<()> {
    active()?;
    let mut child = command()
        .args(["login", "status"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| UNAVAILABLE)?;
    wait(&mut child, Duration::from_secs(6), active).map_err(|_| UNAVAILABLE)?;
    let out = child.wait_with_output().map_err(|_| UNAVAILABLE)?;
    if out.status.success()
        && [&out.stdout, &out.stderr]
            .iter()
            .any(|bytes| String::from_utf8_lossy(bytes).contains("Logged in using ChatGPT"))
    {
        Ok(())
    } else {
        Err(UNAVAILABLE)
    }
}

#[derive(Default)]
pub(super) struct Conversation {
    turns: VecDeque<(String, String)>,
}

impl Conversation {
    pub fn clear(&mut self) {
        self.turns.clear();
    }

    pub fn ask(
        &mut self,
        input: &str,
        references: Option<&str>,
        active: impl Fn() -> Result<()>,
    ) -> Result<plan::Intent> {
        if input.chars().count() > 4000 {
            return Ok(plan::Intent::chat(
                "消息太长，请分段发送，每次最多 4000 字。".into(),
            ));
        }
        let plan_enabled = references.is_some();
        let instructions = if plan_enabled {
            plan::INSTRUCTIONS
        } else {
            "只进行普通文字对话，不具备读取或修改爽记的权限。"
        };
        let prompt = format!(
            "你是个人微信上的 ChatGPT 文字助手，默认用中文，适合手机阅读。禁止调用工具、操作电脑或查询文件。{}\n当前时间 {}。以下 JSON 中 history 是先前的 [用户,助手]，question 是这次的请求。只处理当前请求。\n{}",
            instructions,
            chrono::Local::now().format("%Y-%m-%d %A %H:%M"),
            json!({"history":self.turns,"last_result_type":references,"question":input})
        );
        let answer = run(&prompt, plan_enabled, active)?;
        let mut intent = if plan_enabled {
            serde_json::from_str::<plan::Intent>(&answer).map_err(|_| FAILED)?
        } else {
            plan::Intent::chat(answer)
        };
        let summary = if intent.action == plan::Action::Chat {
            if let Some((i, _)) = intent.text.char_indices().nth(MAX_REPLY) {
                intent.text.truncate(i);
                intent.text.push_str("\n…回复过长，请追问需要展开的部分。");
            }
            intent.text.clone()
        } else {
            // Keep database results and one-time confirmations outside the model history.
            format!("已请求本机处理爽记的 {:?}，不代表已保存。", intent.action)
        };
        if self.turns.len() == MAX_HISTORY {
            self.turns.pop_front();
        }
        self.turns.push_back((input.to_owned(), summary));
        Ok(intent)
    }
}

fn run(prompt: &str, plan_enabled: bool, active: impl Fn() -> Result<()>) -> Result<String> {
    active()?;
    let dir = tempfile::tempdir().map_err(|_| FAILED)?;
    let mut cmd = command();
    cmd.current_dir(dir.path())
        .args([
            "exec",
            "--ephemeral",
            "--ignore-user-config",
            "--skip-git-repo-check",
            "--sandbox",
            "read-only",
            "--color",
            "never",
            "--json",
        ])
        .args([
            "-c",
            "web_search=\"disabled\"",
            "-c",
            "project_doc_max_bytes=0",
            "-c",
            "model_reasoning_effort=\"low\"",
            "-c",
            "history.persistence=\"none\"",
            "-c",
            "forced_login_method=\"chatgpt\"",
        ]);
    if plan_enabled {
        let schema = dir.path().join("plan-intent.json");
        std::fs::write(&schema, include_str!("intent.json")).map_err(|_| FAILED)?;
        cmd.arg("--output-schema").arg(schema);
    }
    for feature in [
        "browser_use",
        "computer_use",
        "multi_agent_v2",
        "code_mode",
        "code_mode_host",
        "apps",
        "plugins",
        "hooks",
        "shell_tool",
        "shell_snapshot",
        "unified_exec",
        "view_image",
        "multi_agent",
        "memories",
        "image_generation",
        "remote_plugin",
        "skill_mcp_dependency_install",
    ] {
        cmd.args(["--disable", feature]);
    }
    let mut child = cmd
        .args(["--enable", "skip_host_skill_discovery", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| UNAVAILABLE)?;

    let stdout = child.stdout.take().unwrap();
    let stdin = child.stdin.take().unwrap();
    thread::scope(|scope| {
        let writer = scope.spawn(move || {
            let mut pipe = stdin;
            pipe.write_all(prompt.as_bytes())
        });
        let (stop, failed) = mpsc::channel();
        let reader = scope.spawn(move || {
            let result = final_text(BufReader::new(stdout.take(2 * 1024 * 1024)));
            if result.is_err() {
                let _ = stop.send(());
            }
            result
        });
        wait(&mut child, TIME_LIMIT, || {
            active()?;
            if failed.try_recv().is_ok() {
                Err(FAILED)
            } else {
                Ok(())
            }
        })?;
        writer.join().unwrap().map_err(|_| FAILED)?;
        reader.join().unwrap()
    })
}

fn final_text(stream: impl BufRead) -> Result<String> {
    let mut answer = None;
    let mut complete = false;
    let mut started = false;
    for line in stream.lines() {
        let event: Value = serde_json::from_str(&line.map_err(|_| FAILED)?).map_err(|_| FAILED)?;
        match event["type"].as_str() {
            Some("thread.started") => {}
            Some("turn.started") => started = true,
            Some("turn.completed") => complete = true,
            Some("item.started" | "item.updated" | "item.completed") => {
                match event["item"]["type"].as_str() {
                    Some("agent_message") if event["type"] == "item.completed" => {
                        answer = event["item"]["text"]
                            .as_str()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned);
                    }
                    // The CLI reports disabled Code Mode and skill discovery as startup warnings.
                    Some("error")
                        if !started
                            && event["item"]["message"].as_str().is_some_and(|s| {
                                s.starts_with(
                                    "Under-development features enabled: skip_host_skill_discovery",
                                ) || s.starts_with(
                                    "Code Mode is unavailable because code-mode host is disabled",
                                )
                            }) => {}
                    Some("agent_message" | "reasoning") => {}
                    _ => return Err(FAILED),
                }
            }
            _ => return Err(FAILED),
        }
    }
    if complete {
        answer.ok_or(FAILED)
    } else {
        Err(FAILED)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_final_successful_answer_is_forwarded() {
        let sample = r#"{"type":"item.completed","item":{"type":"agent_message","text":"progress"}}
{"type":"item.completed","item":{"type":"agent_message","text":"最终答复"}}"#;
        assert_eq!(final_text(sample.as_bytes()), Err(FAILED));
        let good = format!("{sample}\n{}", json!({"type":"turn.completed"}));
        assert_eq!(final_text(good.as_bytes()).unwrap(), "最终答复");
        for kind in [
            "command_execution",
            "mcp_tool_call",
            "web_search",
            "file_change",
        ] {
            let bad = format!(
                "{}\n{good}",
                json!({"type":"item.started","item":{"type":kind}})
            );
            assert_eq!(final_text(bad.as_bytes()), Err(FAILED));
        }
    }

    #[test]
    #[ignore = "Uses the local ChatGPT account for two synthetic messages"]
    fn chatgpt_roundtrip() {
        check_login(|| Ok(())).unwrap();
        let mut conversation = Conversation::default();
        let one = conversation
            .ask("请记住代号蓝莓。只回复收到。", None, || Ok(()))
            .unwrap();
        assert!(one.text.contains("收到"));
        let two = conversation
            .ask("刚才的代号是什么？只回复代号。", None, || Ok(()))
            .unwrap();
        assert!(two.text.contains("蓝莓"));
        conversation.clear();
        assert!(conversation.turns.is_empty());
    }
}
