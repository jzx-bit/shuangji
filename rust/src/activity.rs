//! Shared activity store for the desktop, local reminders and MCP. Keep the
//! original three tables readable by older Plan windows and clients.
use anyhow::{Context as _, Result, ensure};
use chrono::{DateTime, Days, Local, NaiveDate, NaiveTime};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::Serialize;
use std::{path::Path, time::Duration};

pub fn open(database: &Path) -> Result<Connection> {
    let path = crate::platform::sidecar(database, "activity");
    match crate::platform::private_file_options().open(&path) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    let db = Connection::open(path)?;
    db.busy_timeout(Duration::from_millis(350))?;
    db.pragma_update(None, "foreign_keys", true)?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS sessions(
        finished TEXT NOT NULL, title TEXT NOT NULL, seconds INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS habits(
        id INTEGER PRIMARY KEY, name TEXT NOT NULL, archived INTEGER NOT NULL DEFAULT 0);
        CREATE TABLE IF NOT EXISTS checkins(
        habit INTEGER NOT NULL REFERENCES habits(id), day TEXT NOT NULL, PRIMARY KEY(habit,day));
        CREATE TABLE IF NOT EXISTS habit_settings(
        habit INTEGER PRIMARY KEY REFERENCES habits(id) ON DELETE CASCADE,
        reminder_time TEXT, revision INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS active_focus(
        id INTEGER PRIMARY KEY AUTOINCREMENT, slot INTEGER NOT NULL UNIQUE DEFAULT 1 CHECK(slot=1),
        revision INTEGER NOT NULL, title TEXT NOT NULL, minutes INTEGER NOT NULL,
        started_ms INTEGER, elapsed_ms INTEGER NOT NULL);",
    )?;
    crate::reminders::install(&db)?;
    Ok(db)
}

pub fn parse_time(s: &str) -> Result<NaiveTime> {
    ensure!(
        s.len() == 5 && s.as_bytes()[2] == b':',
        "时间格式应为 HH:MM"
    );
    NaiveTime::parse_from_str(s, "%H:%M").context("请填写 00:00 至 23:59 的时间")
}

pub struct Habit {
    pub id: i64,
    pub name: String,
    pub checked: [bool; 7],
    pub archived: bool,
    pub reminder_time: Option<String>,
    pub revision: i64,
}

pub fn habits(db: &Connection, today: NaiveDate) -> Result<Vec<Habit>> {
    let mut items: Vec<Habit> = vec![];
    let start = today - Days::new(6);
    let mut q = db.prepare(
        "SELECT h.id,h.name,h.archived,c.day,s.reminder_time,coalesce(s.revision,1)
        FROM habits h LEFT JOIN habit_settings s ON s.habit=h.id LEFT JOIN checkins c
        ON c.habit=h.id AND c.day BETWEEN ?1 AND ?2 ORDER BY h.id",
    )?;
    let mut rows = q.query(params![start.to_string(), today.to_string()])?;
    while let Some(row) = rows.next()? {
        let id = row.get(0)?;
        if items.last().is_none_or(|h| h.id != id) {
            items.push(Habit {
                id,
                name: row.get(1)?,
                archived: row.get(2)?,
                checked: [false; 7],
                reminder_time: row.get(4)?,
                revision: row.get(5)?,
            });
        }
        if let Some(day) = row.get::<_, Option<String>>(3)? {
            let date = day.parse::<NaiveDate>()?;
            items.last_mut().unwrap().checked[(date - start).num_days() as usize] = true;
        }
    }
    Ok(items)
}

pub fn habit(db: &Connection, id: i64) -> Result<Habit> {
    habits(db, Local::now().date_naive())?
        .into_iter()
        .find(|h| h.id == id)
        .context("没有找到这个习惯")
}

fn validate(name: &str, reminder: Option<&str>) -> Result<()> {
    ensure!(
        (1..=100).contains(&name.chars().count()),
        "习惯名称须为 1 到 100 个字符"
    );
    if let Some(time) = reminder {
        parse_time(time)?;
    }
    Ok(())
}

pub fn create(db: &mut Connection, name: &str, reminder: Option<&str>) -> Result<i64> {
    let name = name.trim();
    validate(name, reminder)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute("INSERT INTO habits(name) VALUES(?1)", [name])?;
    let id = tx.last_insert_rowid();
    tx.execute(
        "INSERT INTO habit_settings(habit,reminder_time,revision) VALUES(?1,?2,1)",
        params![id, reminder],
    )?;
    tx.commit()?;
    Ok(id)
}

#[derive(Default)]
pub struct Edit<'a> {
    pub name: Option<&'a str>,
    pub archived: Option<bool>,
    pub reminder: Option<Option<&'a str>>,
    pub expected_revision: Option<i64>,
}

pub fn update(db: &mut Connection, id: i64, edit: Edit<'_>) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let before = habit(&tx, id)?;
    ensure!(
        edit.expected_revision.is_none_or(|v| v == before.revision),
        "习惯已经修改，请重新读取"
    );
    let name = edit.name.map(str::trim).unwrap_or(&before.name);
    let archived = edit.archived.unwrap_or(before.archived);
    let reminder = edit.reminder.unwrap_or(before.reminder_time.as_deref());
    validate(name, reminder)?;
    if name != before.name
        || archived != before.archived
        || reminder != before.reminder_time.as_deref()
    {
        tx.execute(
            "UPDATE habits SET name=?1,archived=?2 WHERE id=?3",
            params![name, archived, id],
        )?;
        tx.execute("INSERT INTO habit_settings(habit,reminder_time,revision) VALUES(?1,?2,?3)
            ON CONFLICT(habit) DO UPDATE SET reminder_time=excluded.reminder_time,revision=excluded.revision",
            params![id,reminder,before.revision+1])?;
    }
    tx.commit()?;
    Ok(())
}

pub fn checkin(db: &mut Connection, id: i64, day: NaiveDate, checked: bool) -> Result<bool> {
    ensure!(day <= Local::now().date_naive(), "不能给未来的日期打卡");
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let archived: bool = tx
        .query_row("SELECT archived FROM habits WHERE id=?1", [id], |r| {
            r.get(0)
        })
        .optional()?
        .context("没有找到这个习惯")?;
    ensure!(!archived, "习惯已归档，请先恢复");
    let sql = if checked {
        "INSERT INTO checkins(habit,day) VALUES(?1,?2) ON CONFLICT DO NOTHING"
    } else {
        "DELETE FROM checkins WHERE habit=?1 AND day=?2"
    };
    let changed = tx.execute(sql, params![id, day.to_string()])? != 0;
    tx.commit()?;
    Ok(changed)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Timer {
    pub id: i64,
    pub revision: i64,
    pub title: String,
    pub minutes: u32,
    pub started_ms: Option<i64>,
    pub elapsed_ms: i64,
}
impl Timer {
    pub fn load(db: &Connection) -> Result<Option<Self>> {
        Ok(db.query_row("SELECT id,revision,title,minutes,started_ms,elapsed_ms FROM active_focus WHERE slot=1",[],|r| Ok(Self{
            id:r.get(0)?,revision:r.get(1)?,title:r.get(2)?,minutes:r.get(3)?,started_ms:r.get(4)?,elapsed_ms:r.get(5)?
        })).optional()?)
    }
    pub fn elapsed(&self, now: i64) -> i64 {
        self.elapsed_ms + self.started_ms.map_or(0, |start| (now - start).max(0))
    }
    pub fn deadline(&self) -> Option<i64> {
        let start = self.started_ms?;
        (self.minutes > 0).then_some(start + self.minutes as i64 * 60_000 - self.elapsed_ms)
    }
    pub fn version(&self) -> (i64, i64) {
        (self.id, self.revision)
    }
}

pub enum Command<'a> {
    Start { title: &'a str, minutes: u32 },
    Pause,
    Resume,
    Finish,
    Cancel,
}

pub fn control(
    db: &mut Connection,
    cmd: Command<'_>,
    expected: Option<(i64, i64)>,
    now: DateTime<Local>,
) -> Result<Option<Timer>> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let current = Timer::load(&tx)?;
    ensure!(
        current.as_ref().map(Timer::version) == expected,
        "专注计时已变化，请刷新后重试"
    );
    let ms = now.timestamp_millis();
    match cmd {
        Command::Start { title, minutes } => {
            ensure!(current.is_none(), "已有专注计时，请先结束当前计时");
            ensure!(
                minutes <= 180 && title.chars().count() <= 1024,
                "专注时长最多 180 分钟，标题最多 1024 个字符"
            );
            tx.execute("INSERT INTO active_focus(revision,title,minutes,started_ms,elapsed_ms) VALUES(1,?1,?2,?3,0)",params![title.trim(),minutes,ms])?;
        }
        action => {
            let timer = current.context("当前没有专注计时")?;
            match action {
                Command::Pause => {
                    ensure!(timer.started_ms.is_some(), "计时已暂停");
                    ensure!(
                        timer.deadline().is_none_or(|at| at > ms),
                        "专注已到时，请结束并记录"
                    );
                    tx.execute("UPDATE active_focus SET elapsed_ms=?1,started_ms=NULL,revision=revision+1 WHERE slot=1",[timer.elapsed(ms)])?;
                }
                Command::Resume => {
                    ensure!(timer.started_ms.is_none(), "正在计时");
                    tx.execute(
                        "UPDATE active_focus SET started_ms=?1,revision=revision+1 WHERE slot=1",
                        [ms],
                    )?;
                }
                Command::Finish => finish(&tx, &timer, now)?,
                Command::Cancel => {
                    tx.execute("DELETE FROM active_focus WHERE slot=1", [])?;
                }
                Command::Start { .. } => unreachable!(),
            }
        }
    }
    let after = Timer::load(&tx)?;
    tx.commit()?;
    Ok(after)
}

pub fn finish(db: &Connection, timer: &Timer, now: DateTime<Local>) -> Result<()> {
    let elapsed = timer.elapsed(now.timestamp_millis()) / 1000;
    let seconds = if timer.minutes == 0 {
        elapsed
    } else {
        elapsed.min(i64::from(timer.minutes) * 60)
    };
    ensure!(seconds > 0, "计时不足一秒，稍后再试");
    let changed = db.execute(
        "DELETE FROM active_focus WHERE id=?1 AND revision=?2",
        params![timer.id, timer.revision],
    )?;
    ensure!(changed == 1, "计时已变化，请刷新后重试");
    db.execute(
        "INSERT INTO sessions(finished,title,seconds) VALUES(?1,?2,?3)",
        params![
            now.format("%Y-%m-%d %H:%M").to_string(),
            timer.title,
            seconds
        ],
    )?;
    Ok(())
}
