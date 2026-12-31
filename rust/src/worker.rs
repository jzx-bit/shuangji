use std::{
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    thread,
    time::Duration,
};

use anyhow::Result;
use eframe::egui;

use crate::{
    backup,
    store::{OrderChange, RevisionConflict, Snapshot, Store, Task, TaskFields, TaskPatch},
};

pub enum Change {
    CreateTask(TaskFields),
    EditTask(Box<Task>, TaskFields),
    Move(i64, TaskPatch),
    Batch(Vec<(i64, TaskPatch)>),
    Reorder(Vec<OrderChange>),
    Reschedule(ScheduleEdit),
    SetCompleted(Box<Task>, bool),
    DeleteTask(Box<Task>),
    CreateProject(String),
    RenameProject(i64, String),
    ConfigureStages(
        i64,
        Vec<String>,
        Vec<crate::store::StageEdit>,
        std::collections::HashSet<i64>,
    ),
    ImportBackup(PathBuf),
    ExportBackup(PathBuf),
}

pub struct ScheduleEdit {
    pub task_id: i64,
    pub revision: i64,
    pub start_date: Option<String>,
    pub due: Option<String>,
}

pub enum Outcome {
    Moved(Box<Change>),
    TaskSaved {
        task_id: i64,
        project_id: i64,
        created: bool,
        due_day: Option<String>,
    },
    TaskDeleted(i64),
    Rescheduled {
        undo: Box<Change>,
        task_id: i64,
    },
    CompletionChanged {
        undo: Box<Change>,
        task_id: i64,
    },
    ProjectSaved(i64),
    StagesSaved,
    BackupImported(backup::Imported),
    BackupExported,
}

pub enum Event {
    Snapshot(Snapshot),
    Changed(Result<Outcome, String>),
    Error(String),
}

pub fn spawn(
    path: PathBuf,
    context: egui::Context,
) -> std::io::Result<(Sender<Change>, Receiver<Event>)> {
    let (changes, requests) = mpsc::channel();
    let (replies, events) = mpsc::channel();
    thread::Builder::new()
        .name("plan-db".into())
        .spawn(move || {
            let emit = |event| {
                let delivered = replies.send(event).is_ok();
                context.request_repaint();
                delivered
            };
            if let Err(error) = run(path, requests, &emit) {
                emit(Event::Error(error.to_string()));
            }
        })?;
    Ok((changes, events))
}

fn run(path: PathBuf, requests: Receiver<Change>, emit: &impl Fn(Event) -> bool) -> Result<()> {
    let mut store = Store::open(&path)?;
    let mut version = store.data_version()?;
    if !emit(Event::Snapshot(store.snapshot()?)) {
        return Ok(());
    }
    loop {
        match requests.recv_timeout(Duration::from_millis(750)) {
            Ok(change) => {
                let result = apply(&path, &mut store, change).map_err(|error| format!("{error:#}"));
                version = store.data_version()?;
                if !emit(Event::Snapshot(store.snapshot()?)) || !emit(Event::Changed(result)) {
                    return Ok(());
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                let next = store.data_version()?;
                if next != version {
                    version = next;
                    if !emit(Event::Snapshot(store.snapshot()?)) {
                        return Ok(());
                    }
                }
            }
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
    }
}

fn apply(path: &Path, store: &mut Store, change: Change) -> Result<Outcome> {
    match change {
        Change::Reorder(mut changes) => {
            store.reorder(&changes)?;
            for change in &mut changes {
                std::mem::swap(&mut change.before, &mut change.after);
            }
            Ok(Outcome::Moved(Box::new(Change::Reorder(changes))))
        }
        Change::Batch(patches) => {
            let undo = store.update_many(patches).map_err(|error| {
                if error.is::<RevisionConflict>() {
                    anyhow::anyhow!("有任务已在别处更新，本次批量操作已取消，请重新选择")
                } else {
                    error
                }
            })?;
            Ok(Outcome::Moved(Box::new(Change::Batch(undo))))
        }
        Change::Move(id, patch) => {
            let before = store.task(id)?;
            let saved = store.update_task(id, patch).map_err(|error| {
                if error.is::<RevisionConflict>() {
                    anyhow::anyhow!("任务已在其他地方更新，请重新拖动")
                } else {
                    error
                }
            })?;
            let mut undo = TaskPatch::edit(before.fields, saved.revision);
            undo.completed = Some(before.completed_at.is_some());
            undo.restore_completion = before.completed_at;
            undo.undo_from = Some(Box::new(saved));
            Ok(Outcome::Moved(Box::new(Change::Move(id, undo))))
        }
        Change::ImportBackup(file) => Ok(Outcome::BackupImported(backup::import(path, &file)?)),
        Change::ExportBackup(file) => {
            backup::export_file(path, &file)?;
            Ok(Outcome::BackupExported)
        }
        Change::CreateTask(fields) => {
            let saved = store.create_task(fields)?;
            Ok(Outcome::TaskSaved {
                task_id: saved.id,
                project_id: saved.fields.project_id,
                created: true,
                due_day: saved.due_day().map(str::to_owned),
            })
        }
        Change::EditTask(original, fields) => {
            let saved = store.update_checked(
                original.id,
                TaskPatch::edit(fields, original.revision),
                Some(&original),
            )?;
            Ok(Outcome::TaskSaved {
                task_id: saved.id,
                project_id: saved.fields.project_id,
                created: false,
                due_day: saved.due_day().map(str::to_owned),
            })
        }
        Change::Reschedule(edit) => {
            let before = store.task(edit.task_id)?;
            let saved = store
                .update_task(
                    edit.task_id,
                    TaskPatch {
                        expected_revision: Some(edit.revision),
                        start_date: edit.start_date.map(Some),
                        due: edit.due.map(Some),
                        ..TaskPatch::default()
                    },
                )
                .map_err(|error| {
                    if error.is::<RevisionConflict>() {
                        anyhow::anyhow!("任务已更新，请按最新排期重新拖动")
                    } else {
                        error
                    }
                })?;
            let undo = TaskPatch {
                expected_revision: Some(saved.revision),
                start_date: Some(before.fields.start_date),
                due: Some(before.fields.due),
                undo_from: Some(Box::new(saved)),
                ..TaskPatch::default()
            };
            Ok(Outcome::Rescheduled {
                undo: Box::new(Change::Move(edit.task_id, undo)),
                task_id: edit.task_id,
            })
        }
        Change::SetCompleted(before, completed) => {
            let id = before.id;
            let saved = store.update_checked(
                id,
                TaskPatch {
                    expected_revision: Some(before.revision),
                    completed: Some(completed),
                    ..TaskPatch::default()
                },
                Some(&before),
            )?;
            let undo = TaskPatch {
                expected_revision: Some(saved.revision),
                completed: Some(before.completed()),
                restore_completion: before.completed_at,
                undo_from: Some(Box::new(saved)),
                ..Default::default()
            };
            Ok(Outcome::CompletionChanged {
                undo: Box::new(Change::Move(id, undo)),
                task_id: id,
            })
        }
        Change::DeleteTask(before) => {
            store.delete_task(before.id, Some(&before))?;
            Ok(Outcome::TaskDeleted(before.id))
        }
        Change::ConfigureStages(id, before, edits, reset) => {
            store.configure_stages(id, &before, &edits, &reset)?;
            Ok(Outcome::StagesSaved)
        }
        Change::CreateProject(name) => Ok(Outcome::ProjectSaved(store.create_project(&name)?)),
        Change::RenameProject(id, name) => {
            store.rename_project(id, &name)?;
            Ok(Outcome::ProjectSaved(id))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_editor_or_undo_cannot_change_an_imported_replacement() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("tasks.db");
        let mut store = Store::open(&path)?;
        let original = store.create_task(TaskFields {
            title: "旧记录".into(),
            ..Default::default()
        })?;
        let Outcome::CompletionChanged { undo, .. } = apply(
            &path,
            &mut store,
            Change::SetCompleted(Box::new(original.clone()), true),
        )?
        else {
            unreachable!()
        };
        let saved = store.task(original.id)?;
        // Model a delete + import that keeps the same ID and revision.
        store
            .0
            .execute("UPDATE tasks SET title='导入记录' WHERE id=?1", [saved.id])?;
        assert!(apply(&path, &mut store, *undo).is_err());
        assert!(
            apply(
                &path,
                &mut store,
                Change::EditTask(Box::new(saved.clone()), original.fields)
            )
            .is_err()
        );
        assert!(
            apply(
                &path,
                &mut store,
                Change::DeleteTask(Box::new(saved.clone()))
            )
            .is_err()
        );
        let replacement = store.task(saved.id)?;
        assert!(replacement.completed());
        assert_eq!(replacement.fields.title, "导入记录");
        Ok(())
    }

    #[test]
    fn order_is_persistent_atomic_and_reversible() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("tasks.db");
        let mut store = Store::open(&path)?;
        let mut tasks = Vec::new();
        for title in ["First", "Second", "Third"] {
            tasks.push(store.create_task(TaskFields {
                title: title.into(),
                ..Default::default()
            })?);
        }
        assert!(store.snapshot()?.order.is_empty());
        let order = |i: usize, rank| OrderChange {
            task_id: tasks[i].id,
            revision: tasks[i].revision,
            before: None,
            after: Some(rank),
        };
        let Outcome::Moved(undo) = apply(
            &path,
            &mut store,
            Change::Reorder(vec![order(0, 2), order(1, 1)]),
        )?
        else {
            unreachable!()
        };
        let mut second = Store::open(&path)?;
        let persisted = second.snapshot()?.order;
        assert_eq!(persisted[&tasks[0].id], 2);
        assert!(second.reorder(&[order(2, 1)]).is_err());
        assert!(second.reorder(&[order(2, 3), order(1, 4)]).is_err());
        assert_eq!(second.snapshot()?.order, persisted);
        apply(&path, &mut second, *undo)?;
        assert!(store.snapshot()?.order.is_empty());
        store.reorder(&[order(0, 1)])?;
        second.delete_task(tasks[0].id, None)?;
        assert!(store.snapshot()?.order.is_empty());
        Ok(())
    }

    #[test]
    fn undo_restores_completion_time_and_rejects_a_concurrent_edit() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("tasks.db");
        let mut store = Store::open(&path)?;
        let task = store.create_task(TaskFields {
            title: "original".into(),
            ..Default::default()
        })?;
        let completed = store.update_task(
            task.id,
            TaskPatch {
                completed: Some(true),
                ..Default::default()
            },
        )?;
        let reopen = |rev| {
            Change::Move(
                task.id,
                TaskPatch {
                    completed: Some(false),
                    expected_revision: Some(rev),
                    ..Default::default()
                },
            )
        };
        let Outcome::Moved(undo) = apply(&path, &mut store, reopen(completed.revision))? else {
            unreachable!()
        };
        apply(&path, &mut store, *undo)?;
        let restored = store.task(task.id)?;
        assert_eq!(restored.completed_at, completed.completed_at);
        let Outcome::Moved(undo) = apply(&path, &mut store, reopen(restored.revision))? else {
            unreachable!()
        };
        store.update_task(
            task.id,
            TaskPatch {
                title: Some("edited".into()),
                ..Default::default()
            },
        )?;
        assert!(apply(&path, &mut store, *undo).is_err());
        assert_eq!(store.task(task.id)?.fields.title, "edited");
        Ok(())
    }
}

#[cfg(test)]
mod batch_tests {
    use super::*;

    #[test]
    fn stale_task_rolls_back_the_whole_batch_in_both_directions() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("batch.db");
        let mut store = Store::open(&path)?;
        let mut external = Store::open(&path)?;
        let mut tasks = Vec::new();
        for name in ["first", "second"] {
            tasks.push(store.create_task(TaskFields {
                title: name.into(),
                ..Default::default()
            })?);
        }
        let batch = |last_revision| {
            Change::Batch(
                tasks
                    .iter()
                    .enumerate()
                    .map(|(index, t)| {
                        (
                            t.id,
                            TaskPatch {
                                expected_revision: Some(if index == 0 {
                                    t.revision
                                } else {
                                    last_revision
                                }),
                                completed: Some(true),
                                ..Default::default()
                            },
                        )
                    })
                    .collect(),
            )
        };
        let external_change = |title: &str| TaskPatch {
            title: Some(title.to_owned()),
            ..Default::default()
        };
        let second = external.update_task(tasks[1].id, external_change("external"))?;
        assert!(apply(&path, &mut store, batch(tasks[1].revision)).is_err());
        assert!(!store.task(tasks[0].id)?.completed());
        let Outcome::Moved(undo) = apply(&path, &mut store, batch(second.revision))? else {
            unreachable!()
        };
        external.update_task(second.id, external_change("edited again"))?;
        assert!(apply(&path, &mut store, *undo).is_err());
        assert!(store.task(tasks[0].id)?.completed());
        assert_eq!(store.task(second.id)?.fields.title, "edited again");
        Ok(())
    }
}
