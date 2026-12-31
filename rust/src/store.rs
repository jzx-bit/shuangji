use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, Utc};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

mod order;
pub(crate) use order::*;
mod stages;
pub(crate) use stages::*;

pub const INBOX_ID: i64 = 1;
const SCHEMA_VERSION: i64 = 2;

#[derive(Debug)]
pub struct RevisionConflict;

impl std::fmt::Display for RevisionConflict {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("This task changed. Open it again before saving your edits.")
    }
}

impl std::error::Error for RevisionConflict {}

const INITIAL_SCHEMA: &str = "CREATE TABLE projects (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL
);
CREATE TABLE tasks (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE RESTRICT,
    title TEXT NOT NULL,
    notes TEXT NOT NULL,
    due TEXT,
    priority INTEGER NOT NULL CHECK(priority BETWEEN 1 AND 4),
    pinned INTEGER NOT NULL CHECK(pinned IN (0, 1)),
    labels TEXT NOT NULL,
    completed_at TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    revision INTEGER NOT NULL DEFAULT 1
);
CREATE INDEX tasks_by_project ON tasks(project_id);
INSERT INTO projects (id, name) VALUES (1, '收件箱');";

#[derive(Clone, Debug)]
pub struct Project {
    pub id: i64,
    pub name: String,
    pub task_count: usize,
    pub open_count: usize,
    pub stages: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TaskFields {
    pub title: String,
    pub notes: String,
    pub project_id: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<String>,
    pub start_date: Option<String>,
    pub due: Option<String>,
    /// None follows the profile default, -1 mutes this task, 0 means at the deadline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reminder_minutes: Option<i32>,
    pub priority: u8,
    pub pinned: bool,
    pub labels: Vec<String>,
}

impl Default for TaskFields {
    fn default() -> Self {
        Self {
            title: String::new(),
            notes: String::new(),
            project_id: INBOX_ID,
            stage: None,
            start_date: None,
            due: None,
            reminder_minutes: None,
            priority: 4,
            pinned: false,
            labels: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Task {
    pub id: i64,
    pub fields: TaskFields,
    pub completed_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub revision: i64,
}

impl Task {
    pub fn completed(&self) -> bool {
        self.completed_at.is_some()
    }

    pub fn due_day(&self) -> Option<&str> {
        self.fields.due.as_deref()?.get(..10)
    }

    pub fn matches_query(&self, query: &str) -> bool {
        query.is_empty()
            || self.fields.title.to_lowercase().contains(query)
            || self.fields.notes.to_lowercase().contains(query)
            || self
                .fields
                .labels
                .iter()
                .any(|label| label.to_lowercase().contains(query))
    }
}

#[derive(Debug, Default)]
pub struct TaskPatch {
    pub title: Option<String>,
    pub notes: Option<String>,
    pub project_id: Option<i64>,
    pub stage: Option<Option<String>>,
    pub start_date: Option<Option<String>>,
    pub due: Option<Option<String>>,
    pub reminder_minutes: Option<Option<i32>>,
    pub priority: Option<u8>,
    pub pinned: Option<bool>,
    pub labels: Option<Vec<String>>,
    pub completed: Option<bool>,
    pub restore_completion: Option<String>,
    pub expected_revision: Option<i64>,
    pub undo_from: Option<Box<Task>>,
}

impl TaskPatch {
    pub fn edit(fields: TaskFields, revision: i64) -> Self {
        Self {
            title: Some(fields.title),
            notes: Some(fields.notes),
            project_id: Some(fields.project_id),
            stage: Some(fields.stage),
            start_date: Some(fields.start_date),
            due: Some(fields.due),
            reminder_minutes: Some(fields.reminder_minutes),
            priority: Some(fields.priority),
            pinned: Some(fields.pinned),
            labels: Some(fields.labels),
            expected_revision: Some(revision),
            ..Self::default()
        }
    }
}

#[derive(Default)]
pub struct Snapshot {
    pub projects: Vec<Project>,
    pub tasks: Vec<Task>,
    pub order: HashMap<i64, i64>,
}

pub struct OrderChange {
    pub task_id: i64,
    pub revision: i64,
    pub before: Option<i64>,
    pub after: Option<i64>,
}

fn task_order(db: &Connection) -> rusqlite::Result<HashMap<i64, i64>> {
    if !db.table_exists(None, "task_order")? {
        return Ok(HashMap::new());
    }
    db.prepare("SELECT task_id, rank FROM task_order")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect()
}

pub struct Store(pub(crate) Connection);

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent)?;
        }
        let mut connection = Connection::open(path)
            .with_context(|| format!("Could not open the database at {}", path.display()))?;
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.pragma_update(None, "foreign_keys", true)?;
        let journal: String =
            connection.pragma_query_value(None, "journal_mode", |row| row.get(0))?;
        if journal != "wal" {
            connection.pragma_update(None, "journal_mode", "WAL")?;
        }
        let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
        ensure!(version <= SCHEMA_VERSION, "此数据库需要更新版本的爽记");
        if version < SCHEMA_VERSION {
            migrate_schema(&mut connection)?;
        } else {
            install_extensions(&mut connection)?;
        }
        Ok(Self(connection))
    }

    pub fn data_version(&self) -> Result<i64> {
        Ok(self
            .0
            .pragma_query_value(None, "data_version", |row| row.get(0))?)
    }

    pub fn snapshot(&mut self) -> Result<Snapshot> {
        let transaction = self.0.transaction()?;
        Ok(Snapshot {
            projects: list_projects(&transaction)?,
            tasks: list_tasks(&transaction)?,
            order: task_order(&transaction)?,
        })
    }

    pub fn reorder(&mut self, changes: &[OrderChange]) -> Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS task_order (
            task_id INTEGER PRIMARY KEY REFERENCES tasks(id) ON DELETE CASCADE,
            rank INTEGER NOT NULL UNIQUE
        )",
        )?;
        {
            let mut current = tx.prepare(
                "SELECT revision, rank FROM tasks
                LEFT JOIN task_order ON task_order.task_id=tasks.id WHERE tasks.id=?1",
            )?;
            let mut save = tx.prepare("INSERT INTO task_order (task_id, rank) VALUES (?1, ?2)")?;
            let mut clear = tx.prepare("DELETE FROM task_order WHERE task_id=?1")?;
            for change in changes {
                let state = current
                    .query_row([change.task_id], |row| Ok((row.get(0)?, row.get(1)?)))
                    .optional()?;
                ensure!(
                    state == Some((change.revision, change.before)),
                    "任务或顺序已更新，请重试"
                );
                clear.execute([change.task_id])?;
            }
            for change in changes {
                if let Some(rank) = change.after {
                    save.execute(params![change.task_id, rank])
                        .context("排序已变化，请刷新后重试")?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn projects(&self) -> Result<Vec<Project>> {
        list_projects(&self.0)
    }

    pub fn task(&self, id: i64) -> Result<Task> {
        read_task(&self.0, id)
    }

    pub fn create_project(&self, name: &str) -> Result<i64> {
        let name = validate_text(name, 100, "Project name")?;
        self.0
            .execute("INSERT INTO projects (name) VALUES (?1)", [name])?;
        Ok(self.0.last_insert_rowid())
    }

    pub fn rename_project(&self, id: i64, name: &str) -> Result<()> {
        self.rename_project_checked(id, name, None)
    }
    pub fn rename_project_checked(
        &self,
        id: i64,
        name: &str,
        previous: Option<&str>,
    ) -> Result<()> {
        ensure!(id != INBOX_ID, "The Inbox has a fixed name");
        let name = validate_text(name, 100, "Project name")?;
        let changed = self.0.execute(
            "UPDATE projects SET name=?1 WHERE id=?2 AND (?3 IS NULL OR name=?3)",
            params![name, id, previous],
        )?;
        ensure!(changed == 1, "Project {id} was not found or was renamed");
        Ok(())
    }

    pub fn create_task(&mut self, mut fields: TaskFields) -> Result<Task> {
        validate_fields(&mut fields)?;
        let transaction = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        check_project(&transaction, fields.project_id)?;
        let now = Utc::now().to_rfc3339();
        transaction.execute(
            "INSERT INTO tasks (project_id, title, notes, due, priority, pinned, labels, created_at, updated_at, start_date)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8, ?9)",
            params![fields.project_id, fields.title, fields.notes, fields.due, fields.priority,
                    fields.pinned, serde_json::to_string(&fields.labels)?, now, fields.start_date],
        )?;
        let id = transaction.last_insert_rowid();
        if fields.reminder_minutes.is_some() {
            assign_reminder(&transaction, id, fields.reminder_minutes)?;
        }
        if fields.stage.is_some() {
            assign_stage(&transaction, id, &fields)?;
        }
        let task = read_task(&transaction, id)?;
        transaction.commit()?;
        Ok(task)
    }

    pub fn update_task(&mut self, id: i64, patch: TaskPatch) -> Result<Task> {
        self.update_checked(id, patch, None)
    }

    pub(crate) fn update_checked(
        &mut self,
        id: i64,
        patch: TaskPatch,
        expected: Option<&Task>,
    ) -> Result<Task> {
        let transaction = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = read_task(&transaction, id)?;
        // An import may reuse a deleted record's ID and revision.
        if expected.is_some_and(|before| before != &current) {
            return Err(RevisionConflict.into());
        }
        let task = Self::write_update(&transaction, &current, patch)?;
        transaction.commit()?;
        Ok(task)
    }

    pub fn update_many(&mut self, changes: Vec<(i64, TaskPatch)>) -> Result<Vec<(i64, TaskPatch)>> {
        let transaction = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut undo = Vec::with_capacity(changes.len());
        for (id, patch) in changes {
            let current = read_task(&transaction, id)?;
            let saved = Self::write_update(&transaction, &current, patch)?;
            if saved.revision != current.revision {
                let mut reverse = TaskPatch::edit(current.fields, saved.revision);
                reverse.completed = Some(current.completed_at.is_some());
                reverse.restore_completion = current.completed_at;
                reverse.undo_from = Some(Box::new(saved));
                undo.push((id, reverse));
            }
        }
        transaction.commit()?;
        Ok(undo)
    }

    fn write_update(
        transaction: &rusqlite::Transaction<'_>,
        current: &Task,
        patch: TaskPatch,
    ) -> Result<Task> {
        let id = current.id;
        check_revision(current, patch.expected_revision)?;
        if patch
            .undo_from
            .as_deref()
            .is_some_and(|expected| expected != current)
        {
            return Err(RevisionConflict.into());
        }
        let mut fields = current.fields.clone();
        if let Some(title) = patch.title {
            fields.title = title;
        }
        if let Some(notes) = patch.notes {
            fields.notes = notes;
        }
        if let Some(project_id) = patch.project_id
            && project_id != fields.project_id
        {
            fields.project_id = project_id;
            fields.stage = None;
        }
        if let Some(stage) = patch.stage {
            fields.stage = stage;
        }
        if let Some(start_date) = patch.start_date {
            fields.start_date = start_date;
        }
        if let Some(due) = patch.due {
            fields.due = due;
        }
        if let Some(minutes) = patch.reminder_minutes {
            fields.reminder_minutes = minutes;
        }
        if let Some(priority) = patch.priority {
            fields.priority = priority;
        }
        if let Some(pinned) = patch.pinned {
            fields.pinned = pinned;
        }
        if let Some(labels) = patch.labels {
            fields.labels = labels;
        }
        validate_fields(&mut fields)?;
        let complete = patch.completed.unwrap_or_else(|| current.completed());
        if fields == current.fields && complete == current.completed() {
            return Ok(current.clone());
        }
        check_project(transaction, fields.project_id)?;
        let now = Utc::now().to_rfc3339();
        let completed_at = complete.then(|| {
            current
                .completed_at
                .clone()
                .or(patch.restore_completion)
                .unwrap_or_else(|| now.clone())
        });
        transaction.execute(
            "UPDATE tasks SET project_id=?1, title=?2, notes=?3, due=?4, priority=?5, pinned=?6,
             labels=?7, completed_at=?8, updated_at=?9, start_date=?10, revision=revision+1 WHERE id=?11",
            params![
                fields.project_id,
                fields.title,
                fields.notes,
                fields.due,
                fields.priority,
                fields.pinned,
                serde_json::to_string(&fields.labels)?,
                completed_at,
                now,
                fields.start_date,
                id
            ],
        )?;
        if fields.reminder_minutes != current.fields.reminder_minutes {
            assign_reminder(transaction, id, fields.reminder_minutes)?;
        }
        if fields.stage != current.fields.stage || fields.project_id != current.fields.project_id {
            assign_stage(transaction, id, &fields)?;
        }
        read_task(transaction, id)
    }

    pub fn delete_task(&mut self, id: i64, expected: Option<&Task>) -> Result<()> {
        let transaction = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let task = read_task(&transaction, id)?;
        if expected.is_some_and(|before| before != &task) {
            return Err(RevisionConflict.into());
        }
        transaction.execute("DELETE FROM tasks WHERE id=?1", [id])?;
        transaction.commit()?;
        Ok(())
    }
}

fn migrate_schema(connection: &mut Connection) -> Result<()> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let version: i64 = transaction.pragma_query_value(None, "user_version", |row| row.get(0))?;
    ensure!(version <= SCHEMA_VERSION, "此数据库需要更新版本的爽记");
    if version == 0 {
        transaction.execute_batch(INITIAL_SCHEMA)?;
    }
    if version < 2 {
        // Keep this constraint in SQLite as an older MCP connection may still be open.
        transaction.execute_batch(
            "ALTER TABLE tasks ADD COLUMN start_date TEXT CHECK (
                start_date IS NULL OR
                (length(start_date) = 10 AND (due IS NULL OR start_date <= substr(due, 1, 10)))
            );",
        )?;
        transaction.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    }
    transaction.commit()?;
    install_extensions(connection)
}

fn install_extensions(connection: &mut Connection) -> Result<()> {
    install_stages(connection)?;
    // Older windows can keep reading the version 2 tables and editing unrelated fields.
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS task_reminders (
        task_id INTEGER PRIMARY KEY REFERENCES tasks(id) ON DELETE CASCADE,
        minutes INTEGER NOT NULL CHECK(minutes BETWEEN -1 AND 10080)
    )",
    )?;
    Ok(())
}

const SELECT_TASKS: &str = "SELECT id, project_id, title, notes, due, priority, pinned, labels,
                            completed_at, created_at, updated_at, revision, start_date,
                            (SELECT name FROM task_stages WHERE task_id=tasks.id),
                            (SELECT minutes FROM task_reminders WHERE task_id=tasks.id) FROM tasks";

pub(crate) fn list_tasks(connection: &Connection) -> rusqlite::Result<Vec<Task>> {
    connection
        .prepare(&format!("{SELECT_TASKS} ORDER BY id DESC"))?
        .query_map([], task_from_row)?
        .collect()
}

fn task_from_row(row: &Row<'_>) -> rusqlite::Result<Task> {
    let labels: String = row.get(7)?;
    let labels = serde_json::from_str(&labels).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(7, rusqlite::types::Type::Text, Box::new(error))
    })?;
    Ok(Task {
        id: row.get(0)?,
        fields: TaskFields {
            project_id: row.get(1)?,
            title: row.get(2)?,
            notes: row.get(3)?,
            start_date: row.get(12)?,
            stage: row.get(13)?,
            reminder_minutes: row.get(14)?,
            due: row.get(4)?,
            priority: row.get(5)?,
            pinned: row.get(6)?,
            labels,
        },
        completed_at: row.get(8)?,
        created_at: row.get(9)?,
        updated_at: row.get(10)?,
        revision: row.get(11)?,
    })
}

fn read_task(connection: &Connection, id: i64) -> Result<Task> {
    connection
        .query_row(&format!("{SELECT_TASKS} WHERE id=?1"), [id], task_from_row)
        .optional()?
        .with_context(|| format!("Task {id} was not found"))
}

fn list_projects(connection: &Connection) -> Result<Vec<Project>> {
    let mut query = connection.prepare(
        "SELECT projects.id, projects.name, COUNT(tasks.id),
                COUNT(CASE WHEN tasks.completed_at IS NULL THEN tasks.id END)
         FROM projects LEFT JOIN tasks ON tasks.project_id = projects.id
         GROUP BY projects.id ORDER BY projects.id",
    )?;
    Ok(query
        .query_map([], |row| {
            Ok(Project {
                id: row.get(0)?,
                name: row.get(1)?,
                task_count: row.get(2)?,
                open_count: row.get(3)?,
                stages: stages_for(connection, row.get(0)?)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

fn check_project(connection: &Connection, id: i64) -> Result<()> {
    let exists: bool = connection.query_row(
        "SELECT EXISTS (SELECT 1 FROM projects WHERE id=?1)",
        [id],
        |row| row.get(0),
    )?;
    ensure!(exists, "Project {id} was not found");
    Ok(())
}

fn check_revision(task: &Task, expected: Option<i64>) -> Result<()> {
    if expected.is_some_and(|revision| revision != task.revision) {
        return Err(RevisionConflict.into());
    }
    Ok(())
}

fn validate_text<'a>(value: &'a str, limit: usize, label: &str) -> Result<&'a str> {
    let value = value.trim();
    ensure!(!value.is_empty(), "{label} cannot be empty");
    ensure!(value.chars().count() <= limit, "{label} is too long");
    Ok(value)
}

pub(crate) fn assign_reminder(db: &Connection, id: i64, minutes: Option<i32>) -> Result<()> {
    if let Some(minutes) = minutes {
        db.execute(
            "INSERT INTO task_reminders(task_id,minutes) VALUES(?1,?2)
            ON CONFLICT(task_id) DO UPDATE SET minutes=excluded.minutes",
            params![id, minutes],
        )?;
    } else {
        db.execute("DELETE FROM task_reminders WHERE task_id=?1", [id])?;
    }
    Ok(())
}

pub(crate) fn validate_fields(fields: &mut TaskFields) -> Result<()> {
    if let Some(minutes) = fields.reminder_minutes {
        ensure!(
            (-1..=10080).contains(&minutes),
            "提醒时间需为 -1（关闭）或提前 0 到 10080 分钟"
        );
    }
    fields.title = validate_text(&fields.title, 1024, "Title")?.to_owned();
    ensure!(fields.notes.chars().count() <= 30_000, "Notes are too long");
    ensure!(
        (1..=4).contains(&fields.priority),
        "Priority must be between 1 and 4"
    );
    ensure!(fields.labels.len() <= 40, "Use up to 40 labels");
    let mut labels = Vec::new();
    for label in &fields.labels {
        let label = validate_text(label, 64, "Label")?;
        if !labels.iter().any(|existing| existing == label) {
            labels.push(label.to_owned());
        }
    }
    fields.labels = labels;
    if let Some(due) = &fields.due {
        fields.due = Some(normalize_due(due)?);
    }
    if let Some(start) = &fields.start_date {
        let start = start.trim();
        ensure!(start.len() == 10, "开始日期请使用 YYYY-MM-DD");
        let date = NaiveDate::parse_from_str(start, "%Y-%m-%d")
            .context("开始日期无效，请使用 YYYY-MM-DD")?;
        let start = date.format("%Y-%m-%d").to_string();
        ensure!(
            fields
                .due
                .as_deref()
                .and_then(|due| due.get(..10))
                .is_none_or(|due| start.as_str() <= due),
            "开始日期不能晚于截止日期"
        );
        fields.start_date = Some(start);
    }
    Ok(())
}

pub fn normalize_due(value: &str) -> Result<String> {
    let value = value.trim();
    if let Ok(date) = NaiveDate::parse_from_str(value, "%Y-%m-%d") {
        return Ok(date.format("%Y-%m-%d").to_string());
    }
    if let Ok(date) = DateTime::parse_from_rfc3339(value) {
        return Ok(date
            .with_timezone(&Local)
            .format("%Y-%m-%dT%H:%M:%S")
            .to_string());
    }
    for format in ["%Y-%m-%dT%H:%M:%S", "%Y-%m-%dT%H:%M", "%Y-%m-%d %H:%M"] {
        if let Ok(date) = NaiveDateTime::parse_from_str(value, format) {
            return Ok(date.format("%Y-%m-%dT%H:%M:%S").to_string());
        }
    }
    bail!("Use YYYY-MM-DD or YYYY-MM-DD HH:MM for the due date");
}

pub fn default_database() -> Result<PathBuf> {
    let directory =
        crate::platform::data_home().context("Could not find the local data directory")?;
    Ok(directory.join("plan").join("plan.db"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrates_a_version_one_task_and_rejects_invalid_legacy_updates() -> Result<()> {
        let mut connection = Connection::open_in_memory()?;
        connection.execute_batch(INITIAL_SCHEMA)?;
        connection.pragma_update(None, "user_version", 1)?;
        connection.execute(
            "INSERT INTO tasks(id, project_id, title, notes, due, priority, pinned, labels,
                               created_at, updated_at, revision)
             VALUES (7, 1, '旧任务', '备注', '2026-12-18T14:00:00', 2, 1, '[\"原标签\"]',
                     '2026-12-01', '2026-12-02', 4)",
            [],
        )?;
        migrate_schema(&mut connection)?;
        migrate_schema(&mut connection)?;
        let mut store = Store(connection);
        let task = store.task(7)?;
        assert_eq!(task.fields.title, "旧任务");
        assert_eq!(task.fields.notes, "备注");
        assert_eq!(task.fields.labels, ["原标签"]);
        assert_eq!(task.fields.due.as_deref(), Some("2026-12-18T14:00:00"));
        assert_eq!(task.fields.start_date, None);
        assert_eq!(task.revision, 4);

        let updated = store.update_task(
            7,
            TaskPatch {
                start_date: Some(Some("2026-12-17".into())),
                expected_revision: Some(4),
                ..TaskPatch::default()
            },
        )?;
        assert_eq!(updated.revision, 5);
        assert!(
            store
                .0
                .execute("UPDATE tasks SET due='2026-12-16' WHERE id=7", [])
                .is_err()
        );
        let task = store.task(7)?;
        assert_eq!(task.fields.due.as_deref(), Some("2026-12-18T14:00:00"));
        assert_eq!(task.fields.start_date.as_deref(), Some("2026-12-17"));
        Ok(())
    }
}
