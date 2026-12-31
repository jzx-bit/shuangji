use super::*;
use crate::activity::{self as data, Command, Edit, Habit, Timer};
use crate::reminders;
use chrono::{Days, Local};
use rusqlite::{Connection, params};

#[derive(Deserialize, schemars::JsonSchema)]
struct Habits {
    #[serde(default)]
    query: String,
    /// false for active only, true for archived only. Omit for both.
    archived: Option<bool>,
    checked_today: Option<bool>,
    limit: Option<usize>,
    #[serde(default)]
    offset: usize,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct HabitDetail {
    habit_id: String,
    /// Local dates to include in check-in history, 1 to 366. Default 30.
    days: Option<u64>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct NewHabit {
    name: String,
    /// Optional daily local time, HH:MM. Skipped after a check-in.
    reminder_time: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct EditHabit {
    habit_id: String,
    name: Option<String>,
    /// true archives, false restores. History is kept.
    archived: Option<bool>,
    /// Optional daily local time, HH:MM.
    reminder_time: Option<String>,
    #[serde(default)]
    clear_reminder: bool,
    expected_revision: Option<i64>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct Checkin {
    habit_id: String,
    /// Local YYYY-MM-DD. Defaults to today. Future dates are not supported.
    date: Option<String>,
    /// true checks in. false removes the check-in for that day.
    checked: bool,
}

fn habit_json(h: &Habit, day: NaiveDate) -> Value {
    let recent: Vec<_> = h
        .checked
        .iter()
        .enumerate()
        .filter(|(_, c)| **c)
        .map(|(i, _)| (day - Days::new(6 - i as u64)).to_string())
        .collect();
    json!({"id":h.id.to_string(),"name":h.name,"archived":h.archived,"revision":h.revision,
        "reminder_time":h.reminder_time,"checked_today":h.checked[6],"last_7_days":recent,"week_count":recent.len()})
}

fn timer_json(t: &Option<Timer>) -> Value {
    let Some(t) = t else { return Value::Null };
    let ms = Local::now().timestamp_millis();
    let elapsed = t.elapsed(ms) / 1000;
    let left = (t.minutes > 0).then(|| (t.minutes as i64 * 60 - elapsed).max(0));
    let state = if left == Some(0) {
        "finished"
    } else if t.started_ms.is_some() {
        "running"
    } else {
        "paused"
    };
    json!({"id":t.id.to_string(),"revision":t.revision,"title":t.title,"minutes":t.minutes,
        "elapsed_seconds":elapsed,"remaining_seconds":left,"status":state})
}

#[derive(Deserialize, schemars::JsonSchema)]
struct Sessions {
    /// Inclusive local date YYYY-MM-DD.
    from: Option<String>,
    /// Inclusive local date YYYY-MM-DD.
    through: Option<String>,
    limit: Option<usize>,
    #[serde(default)]
    offset: usize,
}
#[derive(Deserialize, schemars::JsonSchema)]
struct Start {
    /// Use the current task title. Do not also pass title.
    task_id: Option<String>,
    title: Option<String>,
    /// Default 25. 1 to 180 for countdown or 0 for a stopwatch.
    minutes: Option<u32>,
}
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
enum TimerAction {
    Pause,
    Resume,
    Finish,
    Cancel,
}
#[derive(Deserialize, schemars::JsonSchema)]
struct Control {
    /// From get_focus. Prevents changing another timer.
    timer_id: String,
    expected_revision: i64,
    action: TimerAction,
}

impl PlanServer {
    fn activity(
        &self,
        op: impl FnOnce(&mut Connection) -> Result<Value> + Send + 'static,
    ) -> impl std::future::Future<Output = CallToolResult> + Send {
        let path = self.path.clone();
        blocking_query(move || op(&mut data::open(&path)?))
    }
}

#[tool_router(router=activity_tools,vis="pub(super)")]
impl PlanServer {
    #[tool(
        description = "Find habits by name, archive state or today's check-in. Includes daily reminder time and the last seven days.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn list_habits(&self, Parameters(a): Parameters<Habits>) -> CallToolResult {
        self.activity(move |db| {
            let today = Local::now().date_naive();
            let query = a.query.trim().to_lowercase();
            let rows = data::habits(db, today)?
                .into_iter()
                .filter(|h| {
                    a.archived.is_none_or(|v| v == h.archived)
                        && a.checked_today.is_none_or(|c| c == h.checked[6])
                        && h.name.to_lowercase().contains(&query)
                })
                .map(|h| habit_json(&h, today));
            paged("habits", rows, a.limit, a.offset)
        })
        .await
    }

    #[tool(
        description = "Read a habit, its check-in calendar, current streak through today or yesterday and total check-ins.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn get_habit(&self, Parameters(a): Parameters<HabitDetail>) -> CallToolResult {
        self.activity(move|db|{
            let days=a.days.unwrap_or(30);
            ensure!((1..=366).contains(&days),"days must be between 1 and 366");
            let id=parse_id(&a.habit_id)?;
            let today=Local::now().date_naive();
            let tx=db.transaction()?;
            let h=data::habit(&tx,id)?;
            let from=today-Days::new(days-1);
            let mut dates=vec![];
            let mut streak=0;
            let mut count=0;
            let mut expected=if h.checked[6]{today}else{today.pred_opt().unwrap()};
            let mut q=tx.prepare("SELECT day FROM checkins WHERE habit=?1 ORDER BY day DESC")?;
            for day in q.query_map([id],|r|r.get::<_,String>(0))? {
                let day=day?.parse::<NaiveDate>()?;
                count+=1;
                if day>=from && day<=today{dates.push(day.to_string());}
                if day==expected{streak+=1;expected=day.pred_opt().unwrap();}
            }
            Ok(json!({"habit":habit_json(&h,today),"checkins":dates,"total_checkins":count,"streak":streak,"from":from.to_string()}))
        }).await
    }

    #[tool(
        description = "Create a habit, optionally with a daily HH:MM local reminder.",
        annotations(destructive_hint = false, open_world_hint = false)
    )]
    async fn create_habit(&self, Parameters(a): Parameters<NewHabit>) -> CallToolResult {
        self.activity(move |db| {
            let id = data::create(db, &a.name, a.reminder_time.as_deref())?;
            Ok(json!({"habit":habit_json(&data::habit(db,id)?,Local::now().date_naive())}))
        })
        .await
    }
    #[tool(
        description = "Rename, archive or restore a habit. Set reminder_time or use clear_reminder to stop its daily reminder. Keeps past check-ins.",
        annotations(destructive_hint = true, open_world_hint = false)
    )]
    async fn update_habit(&self, Parameters(a): Parameters<EditHabit>) -> CallToolResult {
        self.activity(move |db| {
            let id = parse_id(&a.habit_id)?;
            ensure!(
                !a.clear_reminder || a.reminder_time.is_none(),
                "Choose reminder_time or clear_reminder"
            );
            ensure!(
                a.name.is_some()
                    || a.archived.is_some()
                    || a.reminder_time.is_some()
                    || a.clear_reminder,
                "Specify a change"
            );
            data::update(
                db,
                id,
                Edit {
                    name: a.name.as_deref(),
                    archived: a.archived,
                    reminder: if a.clear_reminder {
                        Some(None)
                    } else {
                        a.reminder_time.as_deref().map(Some)
                    },
                    expected_revision: a.expected_revision,
                },
            )?;
            Ok(json!({"habit":habit_json(&data::habit(db,id)?,Local::now().date_naive())}))
        })
        .await
    }
    #[tool(
        description = "Check in, backfill, or undo one day of a habit. Repeating the same request does not toggle the result.",
        annotations(
            destructive_hint = true,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn set_habit_checkin(&self, Parameters(a): Parameters<Checkin>) -> CallToolResult {
        self.activity(move|db|{
            let id=parse_id(&a.habit_id)?;
            let date=a.date.as_deref().map(date).transpose()?.unwrap_or_else(||Local::now().date_naive());
            let changed=data::checkin(db,id,date,a.checked)?;
            Ok(json!({"habit_id":a.habit_id,"date":date.to_string(),"checked":a.checked,"changed":changed}))
        }).await
    }

    #[tool(
        description = "Get the current shared countdown or stopwatch. Use its id and revision for control_focus.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn get_focus(&self) -> CallToolResult {
        self.activity(|db| Ok(json!({"timer":timer_json(&Timer::load(db)?)})))
            .await
    }

    #[tool(
        description = "List focus history and totals for a local date range. Each record includes its title and seconds.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn list_focus_sessions(&self, Parameters(a): Parameters<Sessions>) -> CallToolResult {
        self.activity(move|db|{
            let from=a.from.as_deref().map(date).transpose()?.map(|v|v.to_string()).unwrap_or_else(||"0001-01-01".into());
            let through=a.through.as_deref().map(date).transpose()?.map(|v|v.to_string()).unwrap_or_else(||Local::now().date_naive().to_string());
            ensure!(from<=through,"from must not be after through");
            let limit=limit(a.limit)?;
            let tx=db.transaction()?;
            let (total,seconds):(usize,u64)=tx.query_row(
                "SELECT count(*),coalesce(sum(seconds),0) FROM sessions WHERE substr(finished,1,10) BETWEEN ?1 AND ?2",
                params![from,through],|r|Ok((r.get(0)?,r.get(1)?)))?;
            let sessions=tx.prepare("SELECT finished,title,seconds FROM sessions WHERE substr(finished,1,10) BETWEEN ?1 AND ?2 ORDER BY finished DESC,rowid DESC LIMIT ?3 OFFSET ?4")?
                .query_map(params![from,through,limit,a.offset],|r|Ok(json!({"finished":r.get::<_,String>(0)?,"title":r.get::<_,String>(1)?,"seconds":r.get::<_,i64>(2)?})))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let next=a.offset.saturating_add(limit);
            Ok(json!({"sessions":sessions,"total":total,"total_seconds":seconds,"next_offset":(next<total).then_some(next)}))
        }).await
    }

    #[tool(
        description = "Start the desktop focus timer for a task or free-form topic. An existing active or paused timer is never replaced.",
        annotations(destructive_hint = false, open_world_hint = false)
    )]
    async fn start_focus(&self, Parameters(a): Parameters<Start>) -> CallToolResult {
        let path = self.path.clone();
        self.activity(move |db| {
            ensure!(
                a.task_id.is_none() || a.title.is_none(),
                "Use task_id or title"
            );
            let title = if let Some(id) = a.task_id {
                Store::open(&path)?.task(parse_id(&id)?)?.fields.title
            } else {
                a.title.unwrap_or_default()
            };
            let timer = data::control(
                db,
                Command::Start {
                    title: &title,
                    minutes: a.minutes.unwrap_or(25),
                },
                None,
                Local::now(),
            )?;
            Ok(json!({"timer":timer_json(&timer)}))
        })
        .await
    }

    #[tool(
        description = "Pause, resume, finish and record, or explicitly cancel a focus session. Cancel discards elapsed time. Read get_focus first.",
        annotations(destructive_hint = true, open_world_hint = false)
    )]
    async fn control_focus(&self, Parameters(a): Parameters<Control>) -> CallToolResult {
        self.activity(move|db|{
            let cmd=match a.action{TimerAction::Pause=>Command::Pause,TimerAction::Resume=>Command::Resume,TimerAction::Finish=>Command::Finish,TimerAction::Cancel=>Command::Cancel};
            let timer=data::control(db,cmd,Some((parse_id(&a.timer_id)?,a.expected_revision)),Local::now())?;
            Ok(json!({"timer":timer_json(&timer),"recorded":matches!(a.action,TimerAction::Finish)}))
        }).await
    }

    #[tool(
        description = "Read task, habit, and focus reminder preferences. Device, privacy and WeChat permissions are managed only in the desktop UI.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn get_notification_settings(&self) -> CallToolResult {
        self.activity(|db| {
            let s = reminders::Settings::load(db)?;
            Ok(public_settings(&s))
        })
        .await
    }

    #[tool(
        description = "Change task lead time, optional all-day time or enable/disable reminder types. Never changes desktop, WeChat, privacy or background permissions.",
        annotations(destructive_hint = true, open_world_hint = false)
    )]
    async fn update_reminder_defaults(
        &self,
        Parameters(a): Parameters<Defaults>,
    ) -> CallToolResult {
        self.activity(move |db| {
            let before = reminders::Settings::load(db)?;
            let mut s = before.clone();
            ensure!(
                !(a.clear_all_day_time && a.all_day_time.is_some()),
                "Choose all_day_time or clear_all_day_time"
            );
            if let Some(t) = a.tasks {
                s.tasks = t;
            }
            if let Some(t) = a.habits {
                s.habits = t;
            }
            if let Some(t) = a.focus {
                s.focus = t;
            }
            if let Some(t) = a.lead_minutes {
                s.lead_minutes = t;
            }
            if a.clear_all_day_time || a.all_day_time.is_some() {
                s.all_day_time = a.all_day_time;
            }
            s.save(db, &before)?;
            Ok(public_settings(&s))
        })
        .await
    }

    #[tool(
        description = "List local reminders coming up in the next 1 to 168 hours. Includes task deadlines, unchecked habits, snoozed alerts and the focus timer.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn list_reminders(&self, Parameters(a): Parameters<Upcoming>) -> CallToolResult {
        let path = self.path.clone();
        blocking_query(move||{
            let db=reminders::open(&path)?;
            let now=Local::now();
            let hours=a.hours.unwrap_or(24);
            ensure!((1..=168).contains(&hours),"hours must be 1 to 168");
            let events=reminders::preview(&db,&reminders::Settings::load(&db)?,now,hours)?;
            paged("reminders",events.into_iter().map(|e|json!({
               "kind":e.kind,"item_id":e.item.to_string(),"title":e.title,"due":e.due,"remind_at":e.scheduled.to_string(),"advance":e.advance
            })),a.limit,a.offset)
        }).await
    }

    #[tool(
        description = "Read the desktop notification center. Timestamps are local. Notification IDs are separate from task and habit IDs.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn list_notifications(&self, Parameters(a): Parameters<Page>) -> CallToolResult {
        let path = self.path.clone();
        blocking_query(move||{
            let db=reminders::open(&path)?;
            let limit=limit(a.limit)?;
            let mut events=reminders::inbox(&db,limit+1,a.offset)?;
            let more=events.len()>limit;
            events.truncate(limit);
            let items=events.into_iter().map(|n|json!({"id":n.id.to_string(),"kind":n.kind,"item_id":n.item.to_string(),
                "title":n.title,"due":n.due,"read":n.seen,"advance":n.advance,"fired_at":local(n.fired),"snoozed_until":n.later.map(local),
                "desktop":delivery(n.desktop),"wechat":delivery(n.wx)})).collect::<Vec<_>>();
            Ok(json!({"notifications":items,"next_offset":more.then_some(a.offset.saturating_add(limit))}))
        }).await
    }
    #[tool(
        description = "Mark a notification read, or snooze it for 1 to 1440 minutes. No arbitrary message or recipient can be supplied.",
        annotations(destructive_hint = true, open_world_hint = false)
    )]
    async fn update_notification(&self, Parameters(a): Parameters<NoticeUpdate>) -> CallToolResult {
        let path = self.path.clone();
        blocking_query(move || {
            let db = reminders::open(&path)?;
            let delay = a.snooze_minutes.unwrap_or(0);
            reminders::mark(
                &db,
                parse_id(&a.notification_id)?,
                delay,
                Local::now().timestamp(),
            )?;
            Ok(json!({"notification_id":a.notification_id,"read":true,"snooze_minutes":delay}))
        })
        .await
    }
}

fn delivery(state: u8) -> &'static str {
    match state {
        0 => "off",
        1 => "pending",
        2 => "submitted",
        3 => "failed",
        4 => "unconfirmed",
        _ => unreachable!(),
    }
}
fn local(seconds: i64) -> String {
    chrono::DateTime::from_timestamp(seconds, 0)
        .unwrap()
        .with_timezone(&Local)
        .to_rfc3339()
}
fn public_settings(s: &reminders::Settings) -> Value {
    json!({"tasks":s.tasks,"lead_minutes":s.lead_minutes,"all_day_time":s.all_day_time,
        "habits":s.habits,"focus":s.focus,"desktop":s.desktop,"background":s.background,
        "show_titles":s.show_titles,"wechat_requested":s.wechat_session.is_some()})
}

#[derive(Deserialize, schemars::JsonSchema)]
struct Defaults {
    tasks: Option<bool>,
    habits: Option<bool>,
    focus: Option<bool>,
    lead_minutes: Option<i32>,
    /// Local HH:MM for tasks with only a date.
    all_day_time: Option<String>,
    #[serde(default)]
    clear_all_day_time: bool,
}
#[derive(Deserialize, schemars::JsonSchema)]
struct Upcoming {
    hours: Option<i64>,
    limit: Option<usize>,
    #[serde(default)]
    offset: usize,
}
#[derive(Deserialize, schemars::JsonSchema)]
struct NoticeUpdate {
    notification_id: String,
    snooze_minutes: Option<u32>,
}
