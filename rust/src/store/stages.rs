use super::*;
use std::collections::HashSet;

pub const PENDING: &str = "待完成";
pub const DONE: &str = "已完成";
pub const OPEN: &str = "全部待办";

#[derive(Clone, Debug, PartialEq)]
pub struct StageEdit {
    pub original: Option<String>,
    pub name: String,
}

pub fn validate_stages<'a>(names: impl IntoIterator<Item = &'a str>) -> Result<()> {
    let mut unique = HashSet::new();
    for name in names {
        ensure!(
            !name.trim().is_empty()
                && name == name.trim()
                && !name.chars().any(char::is_control)
                && name.chars().count() <= 20,
            "状态名称请填写 1 至 20 个字符，不能含换行或首尾空格"
        );
        ensure!(
            !matches!(name, PENDING | DONE | OPEN | "全部" | "全部状态"),
            "「{name}」是保留名称"
        );
        ensure!(unique.insert(name.to_lowercase()), "状态「{name}」重复了");
    }
    Ok(())
}

// Additive tables let an already-running v2 client keep using the task database.
// Its project moves must also clear the old assignment.
pub(super) fn install_stages(db: &mut Connection) -> Result<()> {
    if db.table_exists(None, "project_stages")? {
        return Ok(());
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS project_stages (
            project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
            name TEXT NOT NULL CHECK(length(name) BETWEEN 1 AND 20 AND name NOT IN ('待完成','已完成','全部待办','全部','全部状态')),
            position INTEGER NOT NULL,
            PRIMARY KEY(project_id,name), UNIQUE(project_id,position)
        );
        CREATE TABLE IF NOT EXISTS task_stages (
            task_id INTEGER PRIMARY KEY REFERENCES tasks(id) ON DELETE CASCADE,
            project_id INTEGER NOT NULL,
            name TEXT NOT NULL,
            FOREIGN KEY(project_id,name) REFERENCES project_stages(project_id,name) ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS stage_members ON task_stages(project_id,name);
        CREATE TRIGGER IF NOT EXISTS stage_project_move AFTER UPDATE OF project_id ON tasks
        WHEN NEW.project_id <> OLD.project_id BEGIN
            DELETE FROM task_stages WHERE task_id=NEW.id;
        END;
        CREATE TRIGGER IF NOT EXISTS stage_project_guard BEFORE INSERT ON task_stages
        WHEN NOT EXISTS(SELECT 1 FROM tasks WHERE id=NEW.task_id AND project_id=NEW.project_id)
        BEGIN SELECT RAISE(ABORT,'Task must belong to the status project'); END;"
    )?;
    tx.commit()?;
    Ok(())
}

pub(crate) fn stages_for(db: &Connection, project: i64) -> rusqlite::Result<Vec<String>> {
    db.prepare("SELECT name FROM project_stages WHERE project_id=?1 ORDER BY position")?
        .query_map([project], |r| r.get(0))?
        .collect()
}

pub(crate) fn assign_stage(db: &Connection, id: i64, fields: &TaskFields) -> Result<()> {
    if let Some(name) = &fields.stage {
        let inserted = db.execute(
            "INSERT INTO task_stages(task_id,project_id,name)
             SELECT ?1, project_id, name FROM project_stages WHERE project_id=?2 AND name=?3
             ON CONFLICT(task_id) DO UPDATE SET project_id=excluded.project_id,name=excluded.name",
            params![id, fields.project_id, name],
        )?;
        ensure!(inserted == 1, "当前项目没有状态「{name}」，请重新选择");
    } else {
        db.execute("DELETE FROM task_stages WHERE task_id=?1", [id])?;
    }
    Ok(())
}

pub(crate) fn import_stages(db: &Connection, id: i64, stages: &[String]) -> Result<()> {
    let mut names = stages_for(db, id)?;
    for name in stages {
        if names.contains(name) {
            continue;
        }
        names.push(name.clone());
        db.execute(
            "INSERT INTO project_stages(project_id,name,position) VALUES(?1,?2,?3)",
            params![id, name, names.len() - 1],
        )?;
    }
    validate_stages(names.iter().map(String::as_str))
}

impl Store {
    pub fn configure_stages(
        &mut self,
        project: i64,
        before: &[String],
        edits: &[StageEdit],
        reset: &HashSet<i64>,
    ) -> Result<()> {
        validate_stages(edits.iter().map(|e| e.name.as_str()))?;
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        check_project(&tx, project)?;
        ensure!(
            stages_for(&tx, project)? == before,
            "项目状态已在其他窗口修改，请重新打开设置"
        );
        let mut mapping = HashMap::new();
        for edit in edits {
            if let Some(old) = &edit.original {
                ensure!(
                    before.contains(old) && mapping.insert(old, &edit.name).is_none(),
                    "原状态不匹配，请重新打开设置"
                );
            }
        }
        let assigned = tx
            .prepare("SELECT task_id,name FROM task_stages WHERE project_id=?1")?
            .query_map([project], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let affected = assigned
            .iter()
            .filter(|(_, name)| !mapping.contains_key(name))
            .map(|(id, _)| *id)
            .collect::<HashSet<_>>();
        ensure!(&affected == reset, "受影响的任务已变化，请重新确认后再保存");
        // Rebuild one project's ordered names atomically, including name swaps.
        tx.execute("DELETE FROM project_stages WHERE project_id=?1", [project])?;
        for (index, edit) in edits.iter().enumerate() {
            tx.execute(
                "INSERT INTO project_stages(project_id,name,position) VALUES(?1,?2,?3)",
                params![project, edit.name, index],
            )?;
        }
        let now = Utc::now().to_rfc3339();
        for (task, old) in assigned {
            let next = mapping.get(&old).copied();
            if let Some(name) = next {
                tx.execute(
                    "INSERT INTO task_stages(task_id,project_id,name) VALUES(?1,?2,?3)",
                    params![task, project, name],
                )?;
            }
            if next != Some(&old) {
                tx.execute(
                    "UPDATE tasks SET updated_at=?1,revision=revision+1 WHERE id=?2",
                    params![now, task],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }
}

impl Task {
    pub fn status(&self) -> &str {
        if self.completed() {
            DONE
        } else {
            self.fields.stage.as_deref().unwrap_or(PENDING)
        }
    }
}

impl TaskPatch {
    pub fn set_status(&mut self, name: &str) {
        self.completed = Some(name == DONE);
        if name != DONE {
            self.stage = Some((name != PENDING).then(|| name.to_owned()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(old: Option<&str>, name: &str) -> StageEdit {
        StageEdit {
            original: old.map(str::to_owned),
            name: name.into(),
        }
    }

    fn status(name: &str) -> TaskPatch {
        let mut patch = TaskPatch::default();
        patch.set_status(name);
        patch
    }

    #[test]
    fn reserved_names_and_ambiguous_filters_are_rejected() {
        for name in [PENDING, DONE, OPEN, "全部状态", " ", "中间\n状态", " 测试"] {
            assert!(validate_stages([name]).is_err());
        }
        assert!(validate_stages(["QA", "qa"]).is_err());
    }

    #[test]
    fn completion_counts_and_project_moves_are_independent() -> Result<()> {
        let mut store = Store::open(Path::new(":memory:"))?;
        let a = store.create_project("研发")?;
        let b = store.create_project("日常")?;
        store.configure_stages(a, &[], &[edit(None, "开发完成")], &HashSet::new())?;
        store.configure_stages(b, &[], &[edit(None, "待采购")], &HashSet::new())?;
        let task = store.create_task(TaskFields {
            project_id: a,
            title: "接口".into(),
            ..Default::default()
        })?;
        assert_eq!(task.status(), PENDING);
        let id = task.id;
        let active = store.update_task(id, status("开发完成"))?;
        assert_eq!(store.projects()?[1].open_count, 1);
        assert!(store.update_task(id, status("待采购")).is_err());
        assert_eq!(store.task(id)?, active);
        assert_eq!(store.update_task(id, status(DONE))?.status(), DONE);
        assert_eq!(store.projects()?[1].open_count, 0);
        let reopened = store.update_task(
            id,
            TaskPatch {
                completed: Some(false),
                ..Default::default()
            },
        )?;
        assert_eq!(reopened.status(), "开发完成");
        let undo = store.update_many(vec![(
            id,
            TaskPatch {
                project_id: Some(b),
                ..Default::default()
            },
        )])?;
        assert_eq!(store.task(id)?.status(), PENDING);
        store.update_many(undo)?;
        assert_eq!(store.task(id)?.fields, active.fields);
        // A project move from a running pre-status client also clears the assignment.
        store
            .0
            .execute("UPDATE tasks SET project_id=?1 WHERE id=?2", params![b, id])?;
        assert_eq!(store.task(id)?.status(), PENDING);
        Ok(())
    }

    #[test]
    fn rename_reorder_and_removal_check_assignments_under_the_write_lock() -> Result<()> {
        let mut store = Store::open(Path::new(":memory:"))?;
        let p = store.create_project("客户端")?;
        let none = HashSet::new();
        store.configure_stages(p, &[], &[edit(None, "开发"), edit(None, "测试")], &none)?;
        let task = store.create_task(TaskFields {
            project_id: p,
            title: "窗口".into(),
            stage: Some("开发".into()),
            ..Default::default()
        })?;
        let before = stages_for(&store.0, p)?;
        let changes = [edit(Some("测试"), "测试"), edit(Some("开发"), "联调")];
        store.configure_stages(p, &before, &changes, &none)?;
        let renamed = store.task(task.id)?;
        assert_eq!(renamed.status(), "联调");
        assert_eq!(renamed.revision, task.revision + 1);
        let after = stages_for(&store.0, p)?;
        assert_eq!(after, ["测试", "联调"]);
        assert!(store.configure_stages(p, &before, &changes, &none).is_err());
        let done = store.update_task(task.id, status(DONE))?;
        assert!(store.configure_stages(p, &after, &[], &none).is_err());
        assert_eq!(store.task(task.id)?, done);
        store.configure_stages(p, &after, &[], &HashSet::from([task.id]))?;
        let cleared = store.task(task.id)?;
        assert_eq!(cleared.completed_at, done.completed_at);
        assert_eq!(cleared.fields.stage, None);
        Ok(())
    }
}
