//! Local reminder queue shared by the foreground and background processes.
//! Keep only event identities and delivery status here. Titles are resolved at
//! read/delivery time, so editing or deleting a task cannot leave a stale copy.
mod desktop;

pub mod runtime;
use crate::{activity, store::Store};
use anyhow::{Result, ensure};
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, TimeDelta, Timelike};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub(crate) fn test_desktop() -> Result<()> {
    desktop::send(
        "爽记 · 测试通知",
        "如果看到这条消息，说明电脑通知可以显示。",
    )
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub tasks: bool,
    pub lead_minutes: i32,
    pub all_day_time: Option<String>,
    pub habits: bool,
    pub focus: bool,
    pub desktop: bool,
    pub background: bool,
    pub show_titles: bool,
    // Non-credential random identifier of a particular pairing. A future scan
    // cannot inherit approval, even if the app or OS has restarted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wechat_session: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            tasks: true,
            lead_minutes: 15,
            all_day_time: None,
            habits: true,
            focus: true,
            desktop: true,
            background: true,
            show_titles: false,
            wechat_session: None,
        }
    }
}

pub fn install(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS notification_settings(
        slot INTEGER PRIMARY KEY CHECK(slot=1), settings TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS notifications(
        id INTEGER PRIMARY KEY AUTOINCREMENT, kind TEXT NOT NULL, item INTEGER NOT NULL,
        identity TEXT NOT NULL, due TEXT NOT NULL, fired INTEGER NOT NULL,
        seen INTEGER NOT NULL DEFAULT 0, later INTEGER, desktop INTEGER NOT NULL,
        wx INTEGER NOT NULL, wx_session TEXT,
        UNIQUE(kind,item,identity,due));
        CREATE INDEX IF NOT EXISTS notifications_fired ON notifications(fired);
        CREATE INDEX IF NOT EXISTS notifications_deferred ON notifications(later) WHERE later IS NOT NULL;")?;
    Ok(())
}

impl Settings {
    pub fn load(db: &Connection) -> Result<Self> {
        let raw: Option<String> = db
            .query_row(
                "SELECT settings FROM notification_settings WHERE slot=1",
                [],
                |r| r.get(0),
            )
            .optional()?;
        let data: Self = match raw {
            None => Self::default(),
            Some(json) => serde_json::from_str(&json)?,
        };
        data.validate()?;
        Ok(data)
    }
    fn validate(&self) -> Result<()> {
        ensure!(
            (0..=10080).contains(&self.lead_minutes),
            "任务提前时间应为 0 到 10080 分钟"
        );
        if let Some(t) = &self.all_day_time {
            activity::parse_time(t)?;
        }
        Ok(())
    }
    pub fn save(&self, db: &mut Connection, before: &Self) -> Result<()> {
        self.validate()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure!(
            Self::load(&tx)? == *before,
            "通知设置已在其他窗口改变，请重新打开"
        );
        tx.execute(
            "INSERT INTO notification_settings(slot,settings) VALUES(1,?1)
            ON CONFLICT(slot) DO UPDATE SET settings=excluded.settings",
            [serde_json::to_string(self)?],
        )?;
        if !self.desktop {
            tx.execute("UPDATE notifications SET desktop=0 WHERE desktop=1", [])?;
        }
        if self.wechat_session != before.wechat_session {
            tx.execute(
                "UPDATE notifications SET wx=0,wx_session=NULL WHERE wx=1",
                [],
            )?;
        }
        tx.execute(
            "UPDATE notifications SET desktop=CASE WHEN desktop=1 THEN 0 ELSE desktop END,
            wx=CASE WHEN wx=1 THEN 0 ELSE wx END WHERE
            (kind='task' AND NOT ?1) OR (kind='habit' AND NOT ?2) OR (kind='focus' AND NOT ?3)",
            params![self.tasks, self.habits, self.focus],
        )?;
        tx.commit()?;
        Ok(())
    }
}

pub fn clear_pairing(db: &mut Connection, id: &str) -> Result<()> {
    let original = Settings::load(db)?;
    if original.wechat_session.as_deref() == Some(id) {
        let mut next = original.clone();
        next.wechat_session = None;
        next.save(db, &original)?;
    }
    Ok(())
}

pub fn open(path: &Path) -> Result<Connection> {
    let db = activity::open(path)?;
    db.execute(
        "ATTACH DATABASE CAST(?1 AS TEXT) AS agenda",
        [path.as_os_str().as_encoded_bytes()],
    )?;
    // Do not retain copied task text, account information, or memo contents.
    db.execute_batch("CREATE TEMP VIEW active_alerts AS
        SELECT n.*, COALESCE(t.title,h.name,f.title) AS title
        FROM notifications n
        LEFT JOIN agenda.tasks t ON n.kind='task' AND n.item=t.id
        LEFT JOIN agenda.task_reminders tr ON t.id=tr.task_id
        LEFT JOIN habits h ON n.kind='habit' AND n.item=h.id
        LEFT JOIN habit_settings hs ON hs.habit=h.id
        LEFT JOIN sessions f ON n.kind='focus' AND n.item=f.rowid
        WHERE (t.id IS NOT NULL AND t.completed_at IS NULL AND t.created_at=n.identity AND t.due=n.due AND coalesce(tr.minutes,0)>=0)
           OR (h.id IS NOT NULL AND NOT h.archived AND hs.reminder_time=substr(n.due,12,5)
               AND NOT EXISTS (SELECT 1 FROM checkins WHERE habit=h.id AND day=substr(n.due,1,10)))
           OR (f.rowid IS NOT NULL AND f.finished=n.due);")?;
    Ok(db)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Due {
    pub kind: &'static str,
    pub item: i64,
    pub identity: String,
    pub due: String,
    pub scheduled: NaiveDateTime,
    pub advance: bool,
    pub title: String,
}

fn event_time(
    due: &str,
    minutes: i32,
    settings: &Settings,
) -> Result<Option<(NaiveDateTime, NaiveDateTime)>> {
    if minutes < 0 {
        return Ok(None);
    }
    let (time, lead) = if due.len() == 10 {
        let Some(ref at) = settings.all_day_time else {
            return Ok(None);
        };
        (
            due.parse::<NaiveDate>()?
                .and_time(activity::parse_time(at)?),
            0,
        )
    } else {
        (
            crate::store::normalize_due(due)?.parse::<NaiveDateTime>()?,
            minutes,
        )
    };
    Ok(Some((time - TimeDelta::minutes(lead.into()), time)))
}

fn local_time(seconds: i64) -> NaiveDateTime {
    DateTime::from_timestamp(seconds, 0)
        .unwrap()
        .with_timezone(&Local)
        .naive_local()
}

// Older exports may store a date or a local wall time without an offset.
fn recorded_at(value: &str) -> Option<NaiveDateTime> {
    if let Ok(at) = DateTime::parse_from_rfc3339(value) {
        return Some(at.with_timezone(&Local).naive_local());
    }
    if let Ok(at) = value.parse::<NaiveDateTime>() {
        return Some(at);
    }
    if let Ok(date) = value.parse::<NaiveDate>() {
        return Some(date.into());
    }
    eprintln!("无法识别任务创建时间，保留到期提醒，跳过本次提前提醒");
    None
}

fn upcoming(
    db: &Connection,
    settings: &Settings,
    now: NaiveDateTime,
    until: NaiveDateTime,
) -> Result<Vec<Due>> {
    let mut events = vec![];
    if settings.tasks {
        let mut q = db.prepare(
            "SELECT t.id,t.created_at,t.due,coalesce(r.minutes,?1),t.title,n.fired,
                    (n.desktop=2 OR n.wx=2) AS submitted
             FROM agenda.tasks t LEFT JOIN agenda.task_reminders r ON t.id=r.task_id
             LEFT JOIN notifications n ON n.kind='task' AND n.item=t.id
                 AND n.identity=t.created_at AND n.due=t.due
             WHERE t.completed_at IS NULL AND t.due>=?2 AND t.due<?3",
        )?;
        let mut rows = q.query(params![
            settings.lead_minutes,
            (now - TimeDelta::minutes(30)).date().to_string(),
            (until + TimeDelta::days(8)).date().to_string()
        ])?;
        while let Some(r) = rows.next()? {
            let due: String = r.get(2)?;
            let Some((scheduled, deadline)) = event_time(&due, r.get(3)?, settings)? else {
                continue;
            };
            if deadline < now - TimeDelta::minutes(30) {
                continue;
            }
            // A deadline is distinct from its advance notice, including for
            // an unread or dismissed advance. Never play both on wake-up.
            let previous: Option<i64> = r.get(5)?;
            let created: String = r.get(1)?;
            if let Some(fired) = previous
                && (due.len() == 10 || local_time(fired) >= deadline)
            {
                continue;
            }
            let created_at = recorded_at(&created);
            let late_entry = scheduled < deadline && created_at.is_none_or(|at| at > scheduled);
            // A changed lead time must never turn an earlier advance into a
            // deadline. Only suppress a legacy, already submitted notification
            // from the actual creation second when the deadline has passed.
            if late_entry
                && deadline < now
                && let (Some(fired), Some(created)) = (previous, created_at)
                && local_time(fired) == created.with_nanosecond(0).unwrap()
                && r.get::<_, bool>(6)?
            {
                continue;
            }
            let mut push = |at, advance| -> Result<()> {
                events.push(Due {
                    kind: "task",
                    item: r.get(0)?,
                    identity: r.get(1)?,
                    due: due.clone(),
                    scheduled: at,
                    advance,
                    title: r.get(4)?,
                });
                Ok(())
            };
            if previous.is_none()
                && !late_entry
                && scheduled < deadline
                && scheduled <= until
                && now < deadline
            {
                push(scheduled, true)?;
            }
            if deadline <= until {
                push(deadline, false)?;
            }
        }
    }
    if settings.habits {
        let mut q = db.prepare(
            "SELECT h.id,h.name,s.reminder_time FROM habits h JOIN habit_settings s ON h.id=s.habit
            WHERE NOT h.archived AND s.reminder_time IS NOT NULL
              AND NOT EXISTS(SELECT 1 FROM checkins WHERE habit=h.id AND day=?1)",
        )?;
        let mut date = now.date();
        while date <= until.date() {
            let mut rows = q.query([date.to_string()])?;
            while let Some(r) = rows.next()? {
                let time: String = r.get(2)?;
                let scheduled = date.and_time(activity::parse_time(&time)?);
                if scheduled >= now - TimeDelta::minutes(30) && scheduled <= until {
                    events.push(Due {
                        kind: "habit",
                        advance: false,
                        item: r.get(0)?,
                        identity: String::new(),
                        due: format!("{date}T{time}"),
                        scheduled,
                        title: r.get(1)?,
                    });
                }
            }
            date = date.succ_opt().unwrap();
        }
    }
    events.sort_by_key(|e| e.scheduled);
    Ok(events)
}

/// Include deferred notifications and the shared timer in the same upcoming
/// list. An already announced deadline must not resurface after a snooze.
pub fn preview(
    db: &Connection,
    settings: &Settings,
    now: DateTime<Local>,
    hours: i64,
) -> Result<Vec<Due>> {
    let end = now + TimeDelta::hours(hours);
    let mut events = upcoming(db, settings, now.naive_local(), end.naive_local())?;
    events.retain(|n| n.scheduled > now.naive_local());
    let mut q = db.prepare(
        "SELECT kind,item,identity,due,later,title,fired FROM active_alerts WHERE later>?1 AND later<=?2",
    )?;
    let mut rows = q.query(params![now.timestamp(), end.timestamp()])?;
    while let Some(row) = rows.next()? {
        let kind = match row.get::<_, String>(0)?.as_str() {
            "task" if settings.tasks => "task",
            "habit" if settings.habits => "habit",
            "focus" if settings.focus => "focus",
            _ => continue,
        };
        let item = row.get(1)?;
        let due: String = row.get(3)?;
        let at = DateTime::from_timestamp(row.get(4)?, 0)
            .unwrap()
            .with_timezone(&Local);
        // A snooze before the deadline must not hide the deadline itself.
        let advance = kind == "task" && is_advance(&due, row.get(6)?);
        if advance && !is_advance(&due, at.timestamp()) {
            continue;
        }
        events.retain(|n| {
            n.kind != kind || n.item != item || n.due != due || (kind == "task" && !n.advance)
        });
        events.push(Due {
            kind,
            advance,
            item,
            identity: row.get(2)?,
            due,
            scheduled: at.naive_local(),
            title: row.get(5)?,
        });
    }
    if settings.focus
        && let Some(timer) = activity::Timer::load(db)?
        && let Some(deadline) = timer.deadline()
        && deadline > now.timestamp_millis()
        && deadline <= end.timestamp_millis()
    {
        let scheduled = DateTime::from_timestamp_millis(deadline)
            .unwrap()
            .with_timezone(&Local)
            .naive_local();
        events.push(Due {
            kind: "focus",
            advance: false,
            item: timer.id,
            identity: String::new(),
            due: scheduled.to_string(),
            scheduled,
            title: if timer.title.is_empty() {
                "自由专注".into()
            } else {
                timer.title
            },
        });
    }
    events.sort_by_key(|e| e.scheduled);
    Ok(events)
}

fn queue(db: &Connection, settings: &Settings, event: &Due, now: i64) -> Result<()> {
    db.execute(
        "INSERT INTO notifications(kind,item,identity,due,fired,desktop,wx,wx_session)
        VALUES(?1,?2,?3,?4,?5,?6,?7,?8) ON CONFLICT(kind,item,identity,due) DO NOTHING",
        params![
            event.kind,
            event.item,
            event.identity,
            event.due,
            now,
            settings.desktop,
            settings.wechat_session.is_some(),
            settings.wechat_session
        ],
    )?;
    Ok(())
}

pub fn tick(db: &mut Connection, now: DateTime<Local>) -> Result<()> {
    let now_s = now.timestamp();
    let tx = db.transaction()?;
    let settings = Settings::load(&tx)?;
    let pending = upcoming(&tx, &settings, now.naive_local(), now.naive_local())?;
    for event in pending {
        // Keep the active key compatible with older clients. Archive the
        // advance and enqueue the deadline in the same transaction.
        if event.kind == "task" && !event.advance {
            tx.execute(
                "UPDATE notifications SET kind='task_advance',later=NULL,
                        desktop=CASE WHEN desktop=1 THEN 0 ELSE desktop END,
                        wx=CASE WHEN wx=1 THEN 0 ELSE wx END
                        WHERE kind='task' AND item=?1 AND identity=?2 AND due=?3",
                params![event.item, event.identity, event.due],
            )?;
        }
        if event.kind=="task" || !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM notifications WHERE kind=?1 AND item=?2 AND identity=?3 AND due=?4)",
            params![event.kind,event.item,event.identity,event.due],|r|r.get::<_,bool>(0))? {
            queue(&tx,&settings,&event,now_s)?;
        }
    }
    if let Some(timer) = activity::Timer::load(&tx)?
        && let Some(at) = timer.deadline().filter(|at| *at <= now.timestamp_millis())
    {
        let finished = DateTime::from_timestamp_millis(at)
            .unwrap()
            .with_timezone(&Local);
        activity::finish(&tx, &timer, finished)?;
        if settings.focus && now_s - finished.timestamp() <= 1800 {
            queue(
                &tx,
                &settings,
                &Due {
                    kind: "focus",
                    advance: false,
                    item: tx.last_insert_rowid(),
                    identity: timer.id.to_string(),
                    due: finished.format("%Y-%m-%d %H:%M").to_string(),
                    scheduled: finished.naive_local(),
                    title: timer.title,
                },
                now_s,
            )?;
        }
    }
    if tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM notifications WHERE later<=?1)",
        [now_s],
        |r| r.get::<_, bool>(0),
    )? {
        tx.execute(
            "UPDATE notifications SET later=NULL,seen=0,fired=?1,desktop=?2,wx=?3,wx_session=?4
              WHERE later<=?1 AND later>=?5 AND id IN (SELECT id FROM active_alerts)",
            params![
                now_s,
                settings.desktop,
                settings.wechat_session.is_some(),
                settings.wechat_session,
                now_s - 1800
            ],
        )?;
        tx.execute(
            "UPDATE notifications SET later=NULL WHERE later<=?1",
            [now_s],
        )?;
    }
    let cutoff = now_s - 30 * 86400;
    if tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM notifications WHERE fired<?1)",
        [cutoff],
        |r| r.get::<_, bool>(0),
    )? {
        tx.execute("DELETE FROM notifications WHERE fired<?1", [cutoff])?;
    }
    tx.commit()?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Notice {
    pub id: i64,
    pub kind: String,
    pub item: i64,
    pub title: String,
    pub due: String,
    pub fired: i64,
    pub advance: bool,
    pub seen: bool,
    pub later: Option<i64>,
    pub desktop: u8,
    pub wx: u8,
}

fn is_advance(due: &str, fired: i64) -> bool {
    due.len() > 10
        && crate::store::normalize_due(due)
            .is_ok_and(|v| v > local_time(fired).format("%Y-%m-%dT%H:%M:%S").to_string())
}

fn notice(row: &rusqlite::Row<'_>) -> rusqlite::Result<Notice> {
    let kind: String = row.get(1)?;
    let due: String = row.get(4)?;
    let fired = row.get(5)?;
    Ok(Notice {
        id: row.get(0)?,
        advance: kind == "task" && is_advance(&due, fired),
        kind,
        item: row.get(2)?,
        title: row.get(3)?,
        due,
        fired,
        seen: row.get(6)?,
        later: row.get(7)?,
        desktop: row.get(8)?,
        wx: row.get(9)?,
    })
}

const LIST: &str = "SELECT id,kind,item,title,due,fired,seen,later,desktop,wx FROM active_alerts";
pub fn inbox(db: &Connection, limit: usize, offset: usize) -> Result<Vec<Notice>> {
    Ok(db
        .prepare(&format!(
            "{LIST} ORDER BY seen, fired DESC,id DESC LIMIT ?1 OFFSET ?2"
        ))?
        .query_map(params![limit, offset], notice)?
        .collect::<rusqlite::Result<Vec<_>>>()?)
}

pub fn read_all(db: &Connection) -> Result<usize> {
    Ok(db.execute(
        "UPDATE notifications SET seen=1, desktop=CASE WHEN desktop=1 THEN 0 ELSE desktop END,
        wx=CASE WHEN wx=1 THEN 0 ELSE wx END WHERE NOT seen",
        [],
    )?)
}

pub fn mark(db: &Connection, id: i64, snooze: u32, now: i64) -> Result<()> {
    ensure!(snooze <= 1440, "稍后提醒最多可延迟一天");
    let at = (snooze > 0).then_some(now + i64::from(snooze) * 60);
    let rows=db.execute("UPDATE notifications SET seen=1,later=?1,desktop=CASE WHEN desktop=1 THEN 0 ELSE desktop END,
        wx=CASE WHEN wx=1 THEN 0 ELSE wx END WHERE id=?2 AND id IN (SELECT id FROM active_alerts)",params![at,id])?;
    ensure!(rows == 1, "提醒已失效或目标已完成");
    Ok(())
}

#[derive(Copy, Clone)]
pub enum Channel<'a> {
    Desktop(bool),
    Wechat(&'a str, bool),
}

// 0 disabled, 1 pending, 2 submitted, 3 failed, 4 claimed (never retried on ambiguous delivery).
fn claim(
    db: &mut Connection,
    channel: Channel<'_>,
    now: i64,
) -> Result<Option<(Vec<Notice>, Settings)>> {
    let tx = db.transaction()?;
    let settings = Settings::load(&tx)?;
    if matches!(channel, Channel::Desktop(true) | Channel::Wechat(_, true)) && !settings.background
    {
        return Ok(None);
    }
    let (column, session) = match channel {
        Channel::Desktop(_) if settings.desktop => ("desktop", None),
        Channel::Wechat(s, _) if settings.wechat_session.as_deref() == Some(s) => ("wx", Some(s)),
        _ => return Ok(None),
    };
    let sql = format!(
        "{LIST} WHERE NOT seen AND {column}=1 AND (?1 IS NULL OR wx_session=?1) AND fired BETWEEN ?2 AND ?3 ORDER BY id"
    );
    let rows: Vec<Notice> = tx
        .prepare(&sql)?
        .query_map(params![session, now - 1800, now], notice)?
        .collect::<rusqlite::Result<_>>()?;
    if rows.is_empty() {
        return Ok(None);
    }
    let mut items = vec![];
    for n in rows {
        let enabled = match n.kind.as_str() {
            "task" => {
                settings.tasks
                    && (n.due.len() > 10 || settings.all_day_time.is_some())
                    && (!n.advance || is_advance(&n.due, now))
            }
            "habit" => settings.habits,
            "focus" => settings.focus,
            _ => unreachable!(),
        };
        let state = if enabled { 4 } else { 0 };
        let updated = tx.execute(
            &format!("UPDATE notifications SET {column}=?1 WHERE id=?2 AND {column}=1"),
            params![state, n.id],
        )?;
        if updated == 1 && enabled {
            items.push(n);
        }
    }
    tx.commit()?;
    Ok((!items.is_empty()).then_some((items, settings)))
}

pub fn deliver(
    db: &mut Connection,
    channel: Channel<'_>,
    now: i64,
    send: impl FnOnce(&str, &str) -> Result<()>,
) -> Result<()> {
    let Some((rows, settings)) = claim(db, channel, now)? else {
        return Ok(());
    };
    let column = match channel {
        Channel::Desktop(_) => "desktop",
        Channel::Wechat(_, _) => "wx",
    };
    // Never hold a SQLite transaction across an OS/network call. Re-check
    // eligibility after claiming to catch a concurrent read, edit or check-in.
    let current = Settings::load(db)?;
    let mut ready = vec![];
    for item in rows {
        let eligible=current==settings && db.query_row(
            &format!("SELECT EXISTS(SELECT 1 FROM active_alerts WHERE id=?1 AND fired=?2 AND NOT seen AND {column}=4)"),
            params![item.id,item.fired],|r|r.get::<_,bool>(0))?;
        if eligible {
            ready.push(item);
        } else {
            db.execute(
                &format!(
                    "UPDATE notifications SET {column}=0 WHERE id=?1 AND fired=?2 AND {column}=4"
                ),
                params![item.id, item.fired],
            )?;
        }
    }
    if ready.is_empty() {
        return Ok(());
    }
    let (heading, body) = message(&ready, settings.show_titles);
    let result = send(&heading, &body);
    let state = if result.is_ok() { 2 } else { 3 };
    let tx = db.transaction()?;
    for n in ready {
        tx.execute(
            &format!(
                "UPDATE notifications SET {column}=?1 WHERE id=?2 AND {column}=4 AND fired=?3"
            ),
            params![state, n.id, n.fired],
        )?;
    }
    tx.commit()?;
    result
}

pub(crate) fn message(items: &[Notice], titles: bool) -> (String, String) {
    let heading = if items.len() > 1 {
        format!("爽记 · {} 条提醒", items.len())
    } else {
        match items[0].kind.as_str() {
            "habit" => "爽记 · 习惯打卡",
            "focus" => "爽记 · 专注结束",
            "task" if items[0].advance => "爽记 · 任务提前提醒",
            "task" if items[0].due.len() > 10 => "爽记 · 任务到期",
            _ => "爽记 · 任务提醒",
        }
        .to_string()
    };
    let mut lines = vec![];
    for item in items.iter().take(4) {
        let label = if titles && !item.title.is_empty() {
            item.title
                .chars()
                .filter(|c| !c.is_control())
                .take(70)
                .collect::<String>()
        } else {
            match item.kind.as_str() {
                "habit" => "习惯还未打卡",
                "focus" => "专注已记录",
                _ => "待办任务",
            }
            .to_owned()
        };
        let time = item.due.replace('T', " ");
        let time = time.get(..16).unwrap_or(&time);
        let what = if item.kind == "task" { " 截止" } else { "" };
        lines.push(format!("{label} · {time}{what}"));
    }
    if items.len() > 4 {
        lines.push(format!("另有 {} 条，请打开爽记查看", items.len() - 4));
    }
    (heading, lines.join("\n"))
}

pub fn run_desktop(db: &mut Connection, now: DateTime<Local>, background: bool) -> Result<()> {
    tick(db, now)?;
    deliver(
        db,
        Channel::Desktop(background),
        now.timestamp(),
        desktop::send,
    )
}

#[cfg(test)]
mod tests;
