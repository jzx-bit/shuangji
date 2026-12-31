use crate::{
    memos::{self, Memo, MemoStore, Text},
    store::{self, Project, Store, Task, TaskFields, TaskPatch},
};
use chrono::{Days, Local};
use serde::Deserialize;
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

pub const HELP: &str = "已连接你的爽记。可以问「今天有哪些任务」「查任务 评审」「列出项目」「查备忘录 周会」，也可以说「明天下午三点加个任务：开会」「把第一个改到后天」「完成 #12」。修改前会先发预览，按提示确认或取消。";

pub const INSTRUCTIONS: &str = r#"你是个人微信上的 ChatGPT，有一个本机爽记助手（原名 Plan）负责查询和写入。只输出指定结构。根据当前用户消息判断意图，不使用任何工具。
普通交流或需求不明确时 action=chat，text 为直接回复，简洁回答。仅在用户明确要求使用自己的任务、项目、日程、待办、备忘录时才选爽记动作。不要虚构操作结果、确认码、数据或编号，不要把引用、假设、否定和示例当作命令。一次只做一件事，不支持删除和批量操作。数据结果由本地程序直接发给用户，所有写入需要用户另行确认。
projects 列项目。tasks 查任务，text 是可选关键词，scope 取 open 全部待办、today 今天含逾期、overdue 逾期、week 近7天、done 已完成、all 全部；查某天用 due 和 scope=open。task 查一项详情。
create 新建任务，text 是标题。edit 修改任务，text 仅用于新标题。complete 标记完成，reopen 恢复。project 填具体项目名。priority 1最高，2中，3低，4无，0未指定。due 是本地截止日期 YYYY-MM-DD 或 YYYY-MM-DD HH:MM，清除用 clear。无时间要求时不要编造具体时刻。
memos 查备忘录，text 是关键词。memo 查正文。note 新建备忘录，target 是标题，text 是正文。append 向指定备忘录追加 text。
已有记录的 target 用用户明确给出的 #编号、标题原文，或上次列表的 @序号（第一项用 @1，第二项用 @2）。刚才那条用 @1。不要将上一轮参数传入无关的新请求。没用到的字段填空字符串，scope 默认 open，priority 默认0。"#;

#[derive(Deserialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Chat,
    Projects,
    Tasks,
    Task,
    Create,
    Edit,
    Complete,
    Reopen,
    Memos,
    Memo,
    Note,
    Append,
}
#[derive(Deserialize, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    #[default]
    Open,
    Today,
    Week,
    Overdue,
    Done,
    All,
}
#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Intent {
    pub action: Action,
    pub target: String,
    pub text: String,
    pub scope: Scope,
    pub due: String,
    pub project: String,
    pub priority: u8,
}
impl Intent {
    pub fn chat(text: String) -> Self {
        Self {
            action: Action::Chat,
            text,
            scope: Scope::Open,
            target: String::new(),
            due: String::new(),
            project: String::new(),
            priority: 0,
        }
    }
}

enum Write {
    Create(TaskFields),
    Change(Box<Task>, TaskPatch),
    Note(Text),
    Append(Memo, String),
}

struct Pending {
    code: String,
    until: Instant,
    change: Write,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Task,
    Memo,
}

pub struct Access {
    path: PathBuf,
    last: Vec<(Kind, i64)>,
    pending: Option<Pending>,
}

fn short(s: &str, n: usize) -> String {
    match s.char_indices().nth(n) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_owned(),
    }
}

fn project<'a>(projects: &'a [Project], name: &str) -> Option<&'a Project> {
    if let Some(number) = name.strip_prefix('#')
        && let Ok(id) = number.parse::<i64>()
    {
        return projects.iter().find(|p| p.id == id);
    }
    let mut choices = projects.iter().filter(|p| p.name == name);
    let first = choices.next()?;
    choices.next().is_none().then_some(first)
}

fn date(task: &Task) -> String {
    task.fields
        .due
        .as_deref()
        .map(|s| s.get(..16).unwrap_or(s).replace('T', " "))
        .unwrap_or_else(|| "未排期".to_owned())
}

impl Access {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            last: Vec::new(),
            pending: None,
        }
    }

    pub fn clear(&mut self) {
        self.pending = None;
        self.last.clear();
    }

    fn store(&self) -> anyhow::Result<Store> {
        anyhow::ensure!(self.path.is_file(), "找不到爽记数据库");
        let store = Store::open(&self.path)?;
        store.0.busy_timeout(Duration::ZERO)?;
        Ok(store)
    }

    fn memos(&self) -> anyhow::Result<MemoStore> {
        MemoStore::open(&memos::database_for(&self.path))
    }

    fn propose(&mut self, change: Write, preview: String) -> anyhow::Result<String> {
        if preview.chars().count() > 1200 {
            return Ok("内容太长，无法完整预览。请分段发送，尚未写入。".into());
        }
        let code = format!(
            "{:04}",
            getrandom::u32().map_err(|_| anyhow::anyhow!("random"))? % 10000
        );
        let result =
            format!("待确认 · {preview}\n\n3 分钟内回复「确认 {code}」执行，或发「取消」。");
        self.pending = Some(Pending {
            code,
            until: Instant::now() + Duration::from_secs(180),
            change,
        });
        Ok(result)
    }

    pub fn shortcut(&mut self, input: &str) -> Option<String> {
        let mut intent = Intent::chat(String::new());
        intent.action = Action::Tasks;
        match input.trim().trim_end_matches(['?', '？']) {
            "今天" | "今日" | "今天的任务" | "今天有哪些任务" | "今天有什么任务" => {
                intent.scope = Scope::Today
            }
            "明天" | "明天的任务" | "明天有哪些任务" => {
                intent.due = Local::now().date_naive().succ_opt().unwrap().to_string()
            }
            "近7天" | "近 7 天" | "近七天" => intent.scope = Scope::Week,
            "逾期" | "已逾期" => intent.scope = Scope::Overdue,
            "已完成" => intent.scope = Scope::Done,
            "待办" | "全部待办" | "任务列表" => {}
            "项目" | "项目列表" => intent.action = Action::Projects,
            "备忘录" | "备忘录列表" => intent.action = Action::Memos,
            command => {
                let (verb, words) = command.split_once(' ')?;
                let value = words.trim();
                if value.is_empty() {
                    return None;
                }
                match verb {
                    "查任务" | "查备忘录" => {
                        intent.text = value.to_owned();
                        if verb == "查备忘录" {
                            intent.action = Action::Memos;
                        }
                    }
                    _ if value
                        .strip_prefix('#')
                        .is_some_and(|n| n.parse::<u64>().is_ok()) =>
                    {
                        intent.target = value.to_owned();
                        intent.action = match verb {
                            "任务" => Action::Task,
                            "备忘录" => Action::Memo,
                            "完成" => Action::Complete,
                            "恢复" => Action::Reopen,
                            _ => return None,
                        };
                    }
                    _ => return None,
                }
            }
        }
        Some(
            self.execute(intent)
                .unwrap_or_else(|_| "无法查询爽记，请检查电脑端的数据库。".into()),
        )
    }

    pub fn references(&self) -> &'static str {
        match self.last.first().map(|(kind, _)| kind) {
            Some(Kind::Task) => "上次本机结果是任务，序号用 @1、@2 等。",
            Some(Kind::Memo) => "上次本机结果是备忘录，序号用 @1、@2 等。",
            None => "暂无可引用的本机列表。",
        }
    }

    // Only a new, literal message from the paired user can commit a change.
    pub fn control(&mut self, input: &str) -> Option<String> {
        let input = input.trim();
        if input == "取消" || input == "取消操作" {
            return Some(
                if self.pending.take().is_some() {
                    "已取消，未修改爽记。"
                } else {
                    "没有待确认的操作。"
                }
                .into(),
            );
        }
        if input == "确认"
            || input
                .strip_prefix("确认")
                .is_some_and(|s| s.trim().bytes().all(|b| b.is_ascii_digit()))
        {
            let Some(p) = &self.pending else {
                return Some("没有待确认的操作。".into());
            };
            if p.until <= Instant::now() {
                self.pending = None;
                return Some("确认已过期，请重新发起。".into());
            }
            if input.strip_prefix("确认").unwrap().trim() != p.code {
                return Some("请按上条预览回复「确认 四位数字」，或回复「取消」。".into());
            }
            let change = self.pending.take().unwrap().change;
            return Some(match self.commit(change) {
                Ok(result) => result,
                Err(_) => "未能保存，记录可能已在其他地方修改。请重新查询后再试。".into(),
            });
        }
        self.pending = None;
        None
    }

    fn commit(&mut self, change: Write) -> anyhow::Result<String> {
        let task = match change {
            Write::Create(fields) => self.store()?.create_task(fields)?,
            Write::Change(before, patch) => {
                self.store()?
                    .update_checked(before.id, patch, Some(&before))?
            }
            Write::Append(before, addition) => {
                self.memos()?.append_checked(&before, &addition)?;
                self.last = vec![(Kind::Memo, before.version.id)];
                return Ok(format!(
                    "已追加到备忘录 #{} · {}",
                    before.version.id,
                    short(&before.text.title, 100)
                ));
            }
            Write::Note(text) => {
                let saved = self.memos()?.save(None, text)?;
                self.last = vec![(Kind::Memo, saved.version.id)];
                return Ok(format!(
                    "已保存备忘录 #{} · {}",
                    saved.version.id,
                    short(&saved.text.title, 100)
                ));
            }
        };
        self.last = vec![(Kind::Task, task.id)];
        Ok(format!(
            "已保存任务 #{} · {}\n{} · {}",
            task.id,
            short(&task.fields.title, 150),
            if task.completed() {
                "已完成"
            } else {
                "待办"
            },
            date(&task)
        ))
    }

    fn id(&self, kind: Kind, target: &str) -> Option<i64> {
        if let Some(raw) = target.strip_prefix('@') {
            let index = raw.parse::<usize>().ok()?.checked_sub(1)?;
            let &(ty, id) = self.last.get(index)?;
            return (ty == kind).then_some(id);
        }
        target.strip_prefix('#')?.parse().ok()
    }

    pub fn execute(&mut self, intent: Intent) -> anyhow::Result<String> {
        use Action::*;
        self.pending = None;
        match intent.action {
            Chat => Ok(intent.text),
            Note | Memos | Memo | Append => self.memo_action(intent),
            _ => self.task_action(intent),
        }
    }

    fn task_action(&mut self, q: Intent) -> anyhow::Result<String> {
        use Action::*;
        let snap = self.store()?.snapshot()?;
        if q.action == Projects {
            self.last.clear();
            let mut reply = format!(
                "爽记 · {} 个自建项目",
                snap.projects.len().saturating_sub(1)
            );
            for p in snap
                .projects
                .iter()
                .filter(|p| p.id != store::INBOX_ID)
                .take(15)
            {
                reply.push_str(&format!(
                    "\n#{} {} · {} 项待办",
                    p.id,
                    short(&p.name, 48),
                    p.open_count
                ));
            }
            return Ok(reply);
        }
        let project = if q.project.is_empty() {
            None
        } else {
            let Some(p) = project(&snap.projects, &q.project) else {
                return Ok("找不到唯一项目，请发送「项目」查看列表后使用项目 #编号。".into());
            };
            Some(p)
        };
        if q.priority > 4 {
            return Ok("优先级应为 1 至 4。".into());
        }
        let today = Local::now().date_naive();
        let start = today.to_string();
        let end = (today + Days::new(6)).to_string();
        let due = match q.due.as_str() {
            "" => None,
            "clear" if q.action == Edit => Some(None),
            raw => match store::normalize_due(raw) {
                Ok(s) => Some(Some(s)),
                Err(_) => return Ok("日期无效，请提供明确日期。".into()),
            },
        };
        if q.action == Tasks {
            let keyword = q.text.trim().to_lowercase();
            let mut rows: Vec<_> = snap
                .tasks
                .iter()
                .filter(|t| {
                    let day = t.due_day();
                    let scope = match q.scope {
                        Scope::Open => !t.completed(),
                        Scope::Done => t.completed(),
                        Scope::All => true,
                        Scope::Today => !t.completed() && day.is_some_and(|d| d <= start.as_str()),
                        Scope::Overdue => !t.completed() && day.is_some_and(|d| d < start.as_str()),
                        Scope::Week => !t.completed() && day.is_some_and(|d| d <= end.as_str()),
                    };
                    scope
                        && project.is_none_or(|p| p.id == t.fields.project_id)
                        && (q.priority == 0 || q.priority == t.fields.priority)
                        && due
                            .as_ref()
                            .and_then(|d| d.as_ref())
                            .is_none_or(|d| day == d.get(..10))
                        && t.matches_query(&keyword)
                })
                .collect();
            rows.sort_by_key(|t| {
                (
                    t.completed(),
                    !t.fields.pinned,
                    t.fields.due.is_none(),
                    t.fields.due.as_deref(),
                    t.fields.priority,
                )
            });
            self.last.clear();
            let label = match q.scope {
                Scope::Today => "今天（含逾期）",
                Scope::Week => "近 7 天（含逾期）",
                Scope::Overdue => "已逾期",
                Scope::Done => "已完成",
                Scope::Open if q.due.is_empty() => "待办",
                _ => "爽记",
            };
            let mut reply = format!("{label} · 共 {} 项任务", rows.len());
            for (i, t) in rows.iter().take(12).enumerate() {
                self.last.push((Kind::Task, t.id));
                reply.push_str(&format!(
                    "\n{}. #{} {}{} · {}",
                    i + 1,
                    t.id,
                    if t.completed() { "✓ " } else { "" },
                    short(&t.fields.title, 55),
                    date(t)
                ));
            }
            if rows.len() > 12 {
                reply.push_str("\n显示前 12 项，可按项目或关键词查询。");
            }
            return Ok(reply);
        }
        if q.action == Create {
            let mut fields = TaskFields {
                title: q.text,
                project_id: project.map_or(store::INBOX_ID, |p| p.id),
                due: due.unwrap_or(Some(start)),
                priority: if q.priority == 0 { 4 } else { q.priority },
                ..Default::default()
            };
            if store::validate_fields(&mut fields).is_err() {
                return Ok("请提供有效的任务标题和日期。".into());
            }
            let preview = format!(
                "新建任务「{}」\n{} · {} · 优先级 {}",
                fields.title,
                project.map_or_else(
                    || "未分配项目".to_owned(),
                    |p| format!("项目 #{} {}", p.id, p.name)
                ),
                fields.due.as_deref().unwrap().replace('T', " "),
                fields.priority
            );
            return self.propose(Write::Create(fields), preview);
        }
        let id = self.id(Kind::Task, &q.target);
        let mut matches = snap.tasks.iter().filter(|t| {
            Some(t.id) == id
                || (!q.target.starts_with(['#', '@'])
                    && !q.target.is_empty()
                    && q.target == t.fields.title)
        });
        let Some(t) = matches.next() else {
            return Ok("没找到该任务，请先查任务，再使用 #编号。".into());
        };
        if matches.next().is_some() {
            return Ok("有多条同名任务，请指定 #编号。".into());
        }
        self.last = vec![(Kind::Task, t.id)];
        if q.action == Task {
            return Ok(format!(
                "#{} {}\n{} · {} · 优先级 {}\n{}",
                t.id,
                short(&t.fields.title, 120),
                if t.completed() { "已完成" } else { "待办" },
                date(t),
                t.fields.priority,
                short(&t.fields.notes, 900)
            ));
        }
        let mut patch = TaskPatch {
            expected_revision: Some(t.revision),
            ..Default::default()
        };
        let mut changes = Vec::new();
        match q.action {
            Complete | Reopen => {
                let done = q.action == Complete;
                if done != t.completed() {
                    patch.completed = Some(done);
                    changes.push(if done { "标记完成" } else { "恢复待办" }.to_string());
                }
            }
            Edit => {
                if !q.text.trim().is_empty() && q.text != t.fields.title {
                    changes.push(format!("改名为「{}」", q.text));
                    patch.title = Some(q.text);
                }
                if let Some(mut value) = due {
                    if let Some(d) = &mut value
                        && d.len() == 10
                        && let Some(time) = t.fields.due.as_deref().and_then(|s| s.get(10..))
                    {
                        d.push_str(time);
                    }
                    if value != t.fields.due {
                        if let (Some(d), Some(begin)) = (&value, &t.fields.start_date)
                            && d < begin
                        {
                            return Ok("截止日期早于开始日期，请换一个日期。".into());
                        }
                        changes.push(format!(
                            "截止日期 → {}",
                            value.as_deref().unwrap_or("无日期")
                        ));
                        patch.due = Some(value);
                    }
                }
                if let Some(p) = project
                    && p.id != t.fields.project_id
                {
                    changes.push(format!("移到项目 #{}「{}」", p.id, p.name));
                    patch.project_id = Some(p.id);
                }
                if q.priority > 0 && q.priority != t.fields.priority {
                    changes.push(format!("优先级 → {}", q.priority));
                    patch.priority = Some(q.priority);
                }
            }
            _ => unreachable!(),
        }
        if changes.is_empty() {
            return Ok("没有需要更改的内容。".into());
        }
        self.propose(
            Write::Change(Box::new(t.clone()), patch),
            format!(
                "任务 #{}「{}」\n{}",
                t.id,
                t.fields.title,
                changes.join("\n")
            ),
        )
    }

    fn memo_action(&mut self, q: Intent) -> anyhow::Result<String> {
        use Action::*;
        if q.action == Note {
            if q.text.trim().is_empty() && q.target.trim().is_empty() {
                return Ok("请先提供备忘录内容。".into());
            }
            let preview = format!("新建备忘录「{}」\n{}", q.target, q.text);
            return self.propose(
                Write::Note(Text {
                    title: q.target,
                    body: q.text.into(),
                }),
                preview,
            );
        }
        let mut db = self.memos()?;
        if q.action == Memos {
            let (items, total) = db.page(&q.text, 10, 0)?;
            let mut reply = format!("爽记 · 共 {total} 条备忘录");
            self.last.clear();
            for (i, item) in items.iter().enumerate() {
                self.last.push((Kind::Memo, item.id));
                reply.push_str(&format!(
                    "\n{}. #{} {}",
                    i + 1,
                    item.id,
                    if item.title.is_empty() {
                        "无标题".into()
                    } else {
                        short(&item.title, 70)
                    }
                ));
            }
            return Ok(reply);
        }
        let id = if let Some(id) = self.id(Kind::Memo, &q.target) {
            id
        } else {
            if q.target.is_empty() || q.target.starts_with(['#', '@']) {
                return Ok("请指定备忘录 #编号。".into());
            }
            let (items, total) = db.page(&q.target, 2, 0)?;
            if total != 1 || items[0].title != q.target {
                return Ok("请先查备忘录，再使用 #编号查看或追加。".into());
            }
            items[0].id
        };
        let m = db.get(id)?;
        self.last = vec![(Kind::Memo, id)];
        if q.action == Memo {
            return Ok(format!(
                "备忘录 #{} · {}\n{}",
                id,
                short(&m.text.title, 100),
                short(m.text.body.as_str(), 1100)
            ));
        }
        if q.text.trim().is_empty() {
            return Ok("请提供要追加的正文。".into());
        }
        let preview = format!("向备忘录 #{}「{}」追加\n{}", id, m.text.title, q.text);
        self.propose(Write::Append(m, q.text), preview)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wechat::chatgpt::Conversation;

    fn action(action: Action, target: &str, text: &str) -> Intent {
        Intent {
            action,
            target: target.to_owned(),
            ..Intent::chat(text.to_owned())
        }
    }

    fn confirm(access: &mut Access) -> String {
        let code = access.pending.as_ref().unwrap().code.clone();
        access.control(&format!("确认 {code}")).unwrap()
    }

    #[test]
    fn task_changes_require_confirmation_and_reject_stale_edits() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("isolated.db");
        let mut db = Store::open(&path)?;
        let mut access = Access::new(path);
        let project = db.create_project("设计")?;
        let mut create = action(Action::Create, "", "核对稿件");
        create.priority = 1;
        create.project = "设计".into();
        create.due = "2026-12-30 13:00".into();
        let preview = access.execute(create)?;
        assert!(preview.contains("核对稿件") && preview.contains("设计"));
        assert!(access.control("确认").unwrap().contains("四位"));
        assert!(db.snapshot()?.tasks.is_empty());
        let command = format!("确认 {}", access.pending.as_ref().unwrap().code);
        assert!(confirm(&mut access).contains("已保存"));
        assert!(access.control(&command).unwrap().contains("没有待确认"));
        let items = db.snapshot()?.tasks;
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].fields.project_id, project);
        assert_eq!(items[0].fields.priority, 1);
        let list = access.execute(action(Action::Tasks, "", "稿件"))?;
        assert!(list.contains("#1"));
        let mut edit = action(Action::Edit, "@1", "");
        edit.due = "2027-01-03".into();
        assert!(access.execute(edit)?.contains("13:00"));
        confirm(&mut access);
        assert_eq!(
            db.task(1)?.fields.due.as_deref(),
            Some("2027-01-03T13:00:00")
        );
        access.execute(action(Action::Complete, "#1", ""))?;
        db.update_task(
            1,
            TaskPatch {
                title: Some("电脑端改动".into()),
                ..Default::default()
            },
        )?;
        assert!(confirm(&mut access).contains("未能保存"));
        assert!(!db.task(1)?.completed());
        access.execute(action(Action::Complete, "#1", ""))?;
        access.control("取消");
        assert!(access.pending.is_none());
        access.execute(action(Action::Complete, "#1", ""))?;
        access.pending.as_mut().unwrap().until = Instant::now();
        assert!(confirm(&mut access).contains("过期"));
        assert!(!db.task(1)?.completed());
        access.execute(action(Action::Complete, "#1", ""))?;
        confirm(&mut access);
        assert!(db.task(1)?.completed());
        access.execute(action(Action::Reopen, "#1", ""))?;
        confirm(&mut access);
        assert!(!db.task(1)?.completed());
        Ok(())
    }

    #[test]
    fn memo_isolation_and_concurrent_edits() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("demo.db");
        let mut tasks = Store::open(&path)?;
        let mut memos = MemoStore::open(&memos::database_for(&path))?;
        let mut access = Access::new(path);
        access.execute(action(Action::Note, "周会", "仅本地内容"))?;
        assert_eq!(memos.page("", 10, 0)?.1, 0);
        assert!(confirm(&mut access).contains("已保存"));
        let list = access.execute(action(Action::Memos, "", "周会"))?;
        assert!(list.contains("周会") && !list.contains("仅本地内容"));
        assert!(
            access
                .execute(action(Action::Memo, "@1", ""))?
                .contains("仅本地内容")
        );
        assert!(
            !access
                .execute(action(Action::Complete, "@1", ""))?
                .contains("待确认")
        );
        access.execute(action(Action::Append, "#1", "新增一行"))?;
        confirm(&mut access);
        let memo = memos.get(1)?;
        assert_eq!(memo.text.body.as_str(), "仅本地内容\n新增一行");
        access.execute(action(Action::Append, "#1", "不应写入"))?;
        memos.save(
            Some(memo.version),
            Text {
                title: "已改".into(),
                ..memo.text
            },
        )?;
        assert!(confirm(&mut access).contains("未能保存"));
        assert_eq!(memos.get(1)?.text.title, "已改");
        assert!(tasks.snapshot()?.tasks.is_empty());
        Ok(())
    }

    #[test]
    fn same_id_and_revision_after_import_cannot_reuse_confirmation() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("demo.db");
        let mut db = Store::open(&path)?;
        let mut access = Access::new(path.clone());
        let mut memos = access.memos()?;
        db.create_task(TaskFields {
            title: "原始任务".into(),
            due: Some(Local::now().date_naive().to_string()),
            ..Default::default()
        })?;
        assert!(access.shortcut("今天").unwrap().contains("原始任务"));
        assert!(access.shortcut("查任务 原始").unwrap().contains("原始任务"));
        assert!(access.shortcut("完成 #1").unwrap().contains("待确认"));
        assert!(!db.task(1)?.completed());
        access.control("取消");
        access.execute(action(Action::Complete, "@1", ""))?;
        db.0.execute("UPDATE tasks SET title='导入的任务' WHERE id=1", [])?;
        assert!(confirm(&mut access).contains("未能保存"));
        assert!(!db.task(1)?.completed());
        memos.save(
            None,
            Text {
                title: "原记录".into(),
                body: "内容".to_string().into(),
            },
        )?;
        access.execute(action(Action::Append, "#1", "增加一行"))?;
        let conn = rusqlite::Connection::open(memos::database_for(&path))?;
        conn.execute("UPDATE memos SET body='替换后' WHERE id=1", [])?;
        assert!(confirm(&mut access).contains("未能保存"));
        assert_eq!(memos.get(1)?.text.body.as_str(), "替换后");
        Ok(())
    }

    #[test]
    fn ambiguous_project_names_are_never_selected_by_order() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Store::open(&dir.path().join("demo.db"))?;
        db.create_project("#3")?;
        let id = db.create_project("重复")?;
        db.create_project("重复")?;
        let projects = db.projects()?;
        assert!(project(&projects, "重复").is_none());
        assert_eq!(project(&projects, "#3").unwrap().id, id);
        Ok(())
    }

    #[test]
    #[ignore = "Uses the signed-in ChatGPT account with synthetic questions only"]
    fn natural_language_plan() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("demo.db");
        let mut store = Store::open(&path)?;
        let mut plan = Access::new(path);
        let mut chat = Conversation::default();
        for input in [
            "帮我在爽记里明天下午三点加个任务，叫核对设计稿",
            "看看明天有哪些任务？",
            "把刚刚列出的第一项标记完成",
        ] {
            let intent = chat
                .ask(input, Some(plan.references()), || Ok(()))
                .map_err(anyhow::Error::msg)?;
            println!("{:?}", intent);
            let result = plan.execute(intent)?;
            println!("{result}");
            if plan.pending.is_some() {
                confirm(&mut plan);
            }
            if input.contains("看看") {
                assert!(result.contains("核对设计稿"));
            }
        }
        let t = store.snapshot()?.tasks.remove(0);
        assert!(t.completed());
        assert_eq!(
            t.fields.due,
            Some(format!(
                "{}T15:00:00",
                Local::now().date_naive().succ_opt().unwrap()
            ))
        );
        Ok(())
    }
}
