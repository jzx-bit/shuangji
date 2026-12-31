use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs::File,
    hash::Hash,
    io::{BufReader, BufWriter, Write},
    path::Path,
};

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use crate::{
    memos::{MemoStore, database_for},
    store::{self, INBOX_ID, Store, Task, list_tasks, validate_fields},
};

const FORMAT: &str = "plan-backup";
const VERSION: u32 = 2;

#[derive(Serialize, Deserialize)]
struct Backup {
    format: String,
    version: u32,
    projects: Vec<ProjectRow>,
    tasks: Vec<Task>,
    memos: Vec<MemoRow>,
}

#[derive(Serialize, Deserialize)]
struct ProjectRow {
    id: i64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    stages: Vec<String>,
    name: String,
}

#[derive(Serialize, Deserialize)]
struct MemoRow {
    id: i64,
    revision: i64,
    text: MemoText,
}

#[derive(Serialize, Deserialize, PartialEq, Eq, Hash)]
struct MemoText {
    title: String,
    body: String,
    updated_at: String,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Imported {
    pub projects: usize,
    pub tasks: usize,
    pub memos: usize,
}

impl std::fmt::Display for Imported {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "已导入 {} 个项目、{} 条任务、{} 条备忘录。",
            self.projects, self.tasks, self.memos
        )
    }
}

fn open_profile(database: &Path) -> Result<Store> {
    let store = Store::open(database)?;
    let memos = database_for(database);
    // Run the normal schema checks and migrations before attaching the second database.
    drop(MemoStore::open(&memos)?);
    store.0.execute(
        "ATTACH DATABASE CAST(?1 AS TEXT) AS backup_memos",
        [memos.as_os_str().as_encoded_bytes()],
    )?;
    Ok(store)
}

fn projects(connection: &Connection) -> rusqlite::Result<Vec<ProjectRow>> {
    connection
        .prepare("SELECT id, name FROM projects ORDER BY id")?
        .query_map([], |row| {
            Ok(ProjectRow {
                id: row.get(0)?,
                name: row.get(1)?,
                stages: store::stages_for(connection, row.get(0)?)?,
            })
        })?
        .collect()
}

fn memos(connection: &Connection) -> rusqlite::Result<Vec<MemoRow>> {
    connection
        .prepare(
            "SELECT id, revision, title, body, updated_at FROM backup_memos.memos ORDER BY id",
        )?
        .query_map([], |row| {
            Ok(MemoRow {
                id: row.get(0)?,
                revision: row.get(1)?,
                text: MemoText {
                    title: row.get(2)?,
                    body: row.get(3)?,
                    updated_at: row.get(4)?,
                },
            })
        })?
        .collect()
}

pub fn export(database: &Path, mut destination: impl Write) -> Result<()> {
    let mut profile = open_profile(database)?;
    let transaction = profile.0.transaction()?;
    let projects = projects(&transaction)?;
    let backup = Backup {
        format: FORMAT.to_owned(),
        version: if projects.iter().any(|p| !p.stages.is_empty()) {
            VERSION
        } else {
            1
        },
        projects,
        tasks: list_tasks(&transaction)?,
        memos: memos(&transaction)?,
    };
    transaction.commit()?;
    serde_json::to_writer_pretty(&mut destination, &backup)?;
    destination.write_all(b"\n")?;
    destination.flush()?;
    Ok(())
}

pub fn export_file(database: &Path, path: &Path) -> Result<()> {
    let directory = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty());
    let mut temporary = tempfile::NamedTempFile::new_in(directory.unwrap_or(Path::new(".")))?;
    export(database, BufWriter::new(temporary.as_file_mut()))?;
    temporary.as_file().sync_all()?;
    temporary
        .persist_noclobber(path)
        .context("请选择尚未使用的导出文件名")?;
    Ok(())
}

fn validate(backup: &mut Backup) -> Result<()> {
    ensure!(
        backup.format == FORMAT && matches!(backup.version, 1 | VERSION),
        "无法读取此备份格式，请选择爽记导出的 JSON 文件"
    );
    let mut ids = HashSet::new();
    for project in &mut backup.projects {
        project.name = project.name.trim().to_owned();
        store::validate_stages(project.stages.iter().map(String::as_str))?;
        ensure!(
            valid_id(project.id)
                && ids.insert(project.id)
                && !project.name.is_empty()
                && project.name.chars().count() <= 100,
            "备份中有无效或重复的项目"
        );
    }
    ensure!(ids.contains(&INBOX_ID), "备份缺少收件箱");
    let stages: HashMap<_, _> = backup.projects.iter().map(|p| (p.id, &p.stages)).collect();
    let mut task_ids = HashSet::new();
    for task in &mut backup.tasks {
        ensure!(
            valid_id(task.id)
                && valid_id(task.revision)
                && task_ids.insert(task.id)
                && ids.contains(&task.fields.project_id),
            "备份中有无效的任务或项目引用"
        );
        if let Some(name) = &task.fields.stage {
            ensure!(
                stages[&task.fields.project_id].contains(name),
                "任务状态与项目不匹配"
            );
        }
        validate_fields(&mut task.fields).context("备份中的任务字段无效")?;
    }
    ids.clear();
    for memo in &backup.memos {
        ensure!(
            valid_id(memo.id) && valid_id(memo.revision) && ids.insert(memo.id),
            "备份中有无效或重复的备忘录"
        );
    }
    Ok(())
}

fn valid_id(id: i64) -> bool {
    (1..i64::MAX).contains(&id)
}

fn count_matches<T: Eq + Hash>(items: impl Iterator<Item = T>) -> HashMap<T, usize> {
    let mut counts = HashMap::new();
    for item in items {
        *counts.entry(item).or_default() += 1;
    }
    counts
}

fn take_match<T: Eq + Hash>(counts: &mut HashMap<T, usize>, item: &T) -> bool {
    if let Some(count) = counts.get_mut(item).filter(|count| **count > 0) {
        *count -= 1;
        return true;
    }
    false
}

pub fn import(database: &Path, path: &Path) -> Result<Imported> {
    let file = File::open(path).context("无法打开备份文件")?;
    import_from(database, file)
}

pub(crate) fn import_from(database: &Path, file: File) -> Result<Imported> {
    let mut backup: Backup =
        serde_json::from_reader(BufReader::new(file)).context("无法解析爽记备份文件")?;
    validate(&mut backup)?;

    let mut profile = open_profile(database)?;
    let transaction = profile
        .0
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    // Reserve exact matches first so a second import cannot swap same-name projects.
    let incoming: HashMap<_, _> = backup.projects.iter().map(|p| (p.id, &p.name)).collect();
    let mut project_ids = HashMap::from([(INBOX_ID, INBOX_ID)]);
    let mut occupied = HashSet::new();
    let mut available = HashMap::<_, VecDeque<_>>::new();
    for project in projects(&transaction)?
        .into_iter()
        .filter(|p| p.id != INBOX_ID)
    {
        occupied.insert(project.id);
        if incoming.get(&project.id).copied() == Some(&project.name) {
            project_ids.insert(project.id, project.id);
            continue;
        }
        available
            .entry(project.name)
            .or_default()
            .push_back(project.id);
    }

    let mut imported = Imported::default();
    for p in &backup.projects {
        if !project_ids.contains_key(&p.id)
            && let Some(id) = available.get_mut(&p.name).and_then(VecDeque::pop_front)
        {
            project_ids.insert(p.id, id);
        }
    }
    // Insert free source IDs before SQLite allocates IDs for collisions.
    backup.projects.sort_by_key(|p| occupied.contains(&p.id));
    for project in backup.projects {
        let id = if let Some(&id) = project_ids.get(&project.id) {
            id
        } else {
            transaction.execute(
                "INSERT INTO projects (id, name) VALUES (?1, ?2)",
                params![
                    (!occupied.contains(&project.id)).then_some(project.id),
                    project.name
                ],
            )?;
            imported.projects += 1;
            let id = transaction.last_insert_rowid();
            project_ids.insert(project.id, id);
            id
        };
        store::import_stages(&transaction, id, &project.stages)?;
    }

    let mut known_tasks = count_matches(list_tasks(&transaction)?.into_iter().map(|task| {
        (
            task.fields,
            task.completed_at,
            task.created_at,
            task.updated_at,
        )
    }));
    for mut task in backup.tasks {
        task.fields.project_id = project_ids[&task.fields.project_id];
        let key = (
            task.fields,
            task.completed_at,
            task.created_at,
            task.updated_at,
        );
        if take_match(&mut known_tasks, &key) {
            continue;
        }
        let (fields, completed_at, created_at, updated_at) = &key;
        transaction.execute(
            "INSERT INTO tasks (id, project_id, title, notes, due, priority, pinned, labels,
                                completed_at, created_at, updated_at, revision, start_date)
             VALUES ((SELECT ?1 WHERE NOT EXISTS (SELECT 1 FROM tasks WHERE id = ?1)),
                     ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                task.id,
                fields.project_id,
                fields.title,
                fields.notes,
                fields.due,
                fields.priority,
                fields.pinned,
                serde_json::to_string(&fields.labels)?,
                completed_at,
                created_at,
                updated_at,
                task.revision,
                fields.start_date
            ],
        )?;
        let task_id = transaction.last_insert_rowid();
        if fields.reminder_minutes.is_some() {
            store::assign_reminder(&transaction, task_id, fields.reminder_minutes)?;
        }
        if fields.stage.is_some() {
            store::assign_stage(&transaction, task_id, fields)?;
        }
        imported.tasks += 1;
    }

    let mut known_memos = count_matches(memos(&transaction)?.into_iter().map(|memo| memo.text));
    for memo in backup.memos {
        if take_match(&mut known_memos, &memo.text) {
            continue;
        }
        transaction.execute(
            "INSERT INTO backup_memos.memos (id, title, body, updated_at, revision)
             VALUES ((SELECT ?1 WHERE NOT EXISTS (SELECT 1 FROM backup_memos.memos WHERE id = ?1)),
                     ?2, ?3, ?4, ?5)",
            params![
                memo.id,
                memo.text.title,
                memo.text.body,
                memo.text.updated_at,
                memo.revision
            ],
        )?;
        imported.memos += 1;
    }
    transaction.commit()?;
    Ok(imported)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{memos::Text, store::TaskFields};

    #[test]
    fn round_trip_keeps_live_data_and_record_counts_with_existing_id_collisions() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let source = directory.path().join("source.db");
        let target = directory.path().join("target.db");
        let file = directory.path().join("plan-backup.json");
        let mut source_store = Store::open(&source)?;
        let source_project = source_store.create_project("排期")?;
        let task = source_store.create_task(TaskFields {
            title: "测试任务".into(),
            notes: "测试备注".into(),
            project_id: source_project,
            reminder_minutes: None,
            stage: None,
            due: Some("2026-12-24".into()),
            start_date: Some("2026-12-22".into()),
            labels: vec!["计划".into()],
            pinned: true,
            priority: 1,
        })?;
        source_store.0.execute(
            "INSERT INTO tasks (project_id, title, notes, due, priority, pinned, labels,
                                completed_at, created_at, updated_at, revision, start_date)
             SELECT project_id, title, notes, due, priority, pinned, labels,
                    completed_at, created_at, updated_at, revision, start_date FROM tasks",
            [],
        )?;
        let mut memos_store = MemoStore::open(&database_for(&source))?;
        memos_store.save(
            None,
            Text {
                title: "备忘录".into(),
                body: "测试".to_owned().into(),
            },
        )?;
        Connection::open(database_for(&source))?.execute(
            "INSERT INTO memos (title, body, updated_at, revision)
             SELECT title, body, updated_at, revision FROM memos",
            [],
        )?;
        assert!(source.with_extension("db-wal").exists());
        export_file(&source, &file)?;
        let mut target_store = Store::open(&target)?;
        let existing_project = target_store.create_project("原本项目")?;
        let local_task = target_store.create_task(TaskFields {
            project_id: existing_project,
            title: "原本任务".into(),
            ..TaskFields::default()
        })?;
        assert_eq!(local_task.id, task.id);
        assert_eq!(source_project, existing_project);

        assert_eq!(
            import(&target, &file)?,
            Imported {
                projects: 1,
                tasks: 2,
                memos: 2
            }
        );
        assert_eq!(import(&target, &file)?, Imported::default());
        let merged = target_store.snapshot()?;
        assert_eq!(merged.tasks.len(), 3);
        assert_eq!(target_store.task(local_task.id)?.fields, local_task.fields);
        let imported_project = merged
            .projects
            .iter()
            .find(|project| project.name == "排期")
            .unwrap();
        assert_eq!(imported_project.task_count, 2);
        let mut expected = task.fields;
        expected.project_id = imported_project.id;
        assert!(
            merged
                .tasks
                .iter()
                .filter(|task| task.fields == expected)
                .count()
                == 2
        );
        let mut exported = Vec::new();
        export(&target, &mut exported)?;
        let restored: Backup = serde_json::from_slice(&exported)?;
        assert_eq!(restored.memos.len(), 2);
        assert!(restored.memos.iter().all(|memo| memo.text.body == "测试"));
        assert!(export_file(&target, &file).is_err());
        Ok(())
    }

    #[test]
    fn invalid_data_and_database_write_failure_leave_existing_data_unchanged() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let source = directory.path().join("source.db");
        let target = directory.path().join("target.db");
        let file = directory.path().join("restore.json");
        let mut source_store = Store::open(&source)?;
        source_store.create_task(TaskFields {
            title: "导入测试".into(),
            ..TaskFields::default()
        })?;
        MemoStore::open(&database_for(&source))?.save(
            None,
            Text {
                title: "备忘".into(),
                body: "测试".to_owned().into(),
            },
        )?;
        export_file(&source, &file)?;
        let mut store = Store::open(&target)?;
        let insert = MemoStore::open(&database_for(&target))?;
        Connection::open(database_for(&target))?.execute_batch(
            "CREATE TRIGGER fail_test_import BEFORE INSERT ON memos
             BEGIN SELECT RAISE(ABORT, 'test import failure'); END;",
        )?;
        assert!(import(&target, &file).is_err());
        assert!(store.snapshot()?.tasks.is_empty());
        assert!(insert.get(1).is_err());

        let mut invalid: Backup = serde_json::from_reader(File::open(&file)?)?;
        invalid.tasks[0].fields.project_id = 999;
        serde_json::to_writer(File::create(&file)?, &invalid)?;
        assert!(import(&target, &file).is_err());
        assert!(store.snapshot()?.tasks.is_empty());
        Ok(())
    }

    #[test]
    fn repeated_import_preserves_statuses_of_same_name_projects_with_id_collisions() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("source.db");
        let target = dir.path().join("target.db");
        let file = dir.path().join("restore.json");
        let mut store = Store::open(&source)?;
        for name in ["开发完成", "待付款"] {
            let project_id = store.create_project("同名")?;
            store::import_stages(&store.0, project_id, &[name.into(), "未使用".into()])?;
            store.create_task(TaskFields {
                project_id,
                title: name.into(),
                stage: Some(name.into()),
                ..Default::default()
            })?;
        }
        export_file(&source, &file)?;
        let backup: Backup = serde_json::from_reader(File::open(&file)?)?;
        assert_eq!(backup.version, 2);
        for collide in [true, false] {
            let db = if collide {
                target.clone()
            } else {
                dir.path().join("other.db")
            };
            let mut dest = Store::open(&db)?;
            dest.create_project("本地")?;
            if collide {
                dest.0
                    .execute("INSERT INTO projects(id,name) VALUES (4,'保留')", [])?;
            }
            assert_eq!(import(&db, &file)?.tasks, 2);
            assert_eq!(import(&db, &file)?, Imported::default());
            let data = dest.snapshot()?;
            assert_eq!(data.tasks.len(), 2);
            for task in data.tasks {
                assert_eq!(task.fields.title, task.status());
                assert_eq!(
                    store::stages_for(&dest.0, task.fields.project_id)?,
                    [task.status(), "未使用"]
                );
            }
        }
        Ok(())
    }
}
