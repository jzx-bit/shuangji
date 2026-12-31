use super::*;
use chrono::{Days, Local};
use std::collections::{BTreeMap, HashSet};

#[derive(Deserialize, schemars::JsonSchema)]
struct NewProject {
    name: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct RenameProject {
    project_id: String,
    name: String,
    expected_name: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct Stage {
    /// Present when keeping or renaming an existing status. Omit only for a new one.
    original: Option<String>,
    name: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct Configure {
    project_id: String,
    /// Exact ordered custom_statuses returned by list_projects, excluding fixed endpoints.
    expected_statuses: Vec<String>,
    /// Complete ordered list of custom stages. Keep the fixed 待完成 and 已完成 out.
    statuses: Vec<Stage>,
    /// Explicitly confirmed task IDs reset by removing an assigned status.
    #[serde(default)]
    reset_task_ids: Vec<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct Batch {
    /// One change per task with expected_revision from get_task/list_tasks. All commit or all roll back.
    changes: Vec<UpdateTask>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct Reorder {
    /// IDs in their intended order within one group (pinned, overdue, today, upcoming, later, no date, completed).
    task_ids: Vec<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct MemoChange {
    memo_id: String,
    expected_revision: i64,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct Append {
    memo_id: String,
    expected_revision: i64,
    /// Text to add on a new line, with embedded line breaks preserved.
    text: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
enum ScheduleView {
    Calendar,
    Gantt,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct Schedule {
    /// Calendar selects tasks by due day. Gantt also selects ranges overlapping the window.
    view: ScheduleView,
    /// First local day (YYYY-MM-DD). Defaults to today.
    from: Option<String>,
    /// Last local day inclusive, defaults to 6 days after from.
    through: Option<String>,
    project_id: Option<String>,
    #[serde(default)]
    include_completed: bool,
    limit: Option<usize>,
    #[serde(default)]
    offset: usize,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct Overview {
    project_id: Option<String>,
    /// Optional first day of the summary in local YYYY-MM-DD. Defaults to today.
    from: Option<String>,
    /// Optional last day of the summary inclusive, defaults to 6 days after from.
    through: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct Search {
    query: String,
    /// Result cap per category, 1 to 100. Defaults to 10.
    limit: Option<usize>,
}

fn project(store: &Store, id: i64) -> Result<Value> {
    let projects = store.projects()?;
    let item = projects
        .iter()
        .find(|p| p.id == id)
        .context("Project not found")?;
    Ok(json!({"project":project_json(item)}))
}

fn window(from: Option<String>, through: Option<String>) -> Result<(String, String)> {
    let from = from
        .as_deref()
        .map(date)
        .transpose()?
        .unwrap_or_else(|| Local::now().date_naive());
    let through = through
        .as_deref()
        .map(date)
        .transpose()?
        .unwrap_or(from + Days::new(6));
    ensure!(through >= from, "through must be on or after from");
    Ok((from.to_string(), through.to_string()))
}

#[tool_router(router=workspace_tools,vis="pub(super)")]
impl PlanServer {
    #[tool(
        description = "Create a project. Use configure_project_statuses afterwards to add custom stages.",
        annotations(destructive_hint = false, open_world_hint = false)
    )]
    async fn create_project(&self, Parameters(a): Parameters<NewProject>) -> CallToolResult {
        self.query(move |store| project(store, store.create_project(&a.name)?))
            .await
    }
    #[tool(
        description = "Rename a project by ID, optionally checking its old name. The default unassigned project cannot be renamed.",
        annotations(destructive_hint = true, open_world_hint = false)
    )]
    async fn rename_project(&self, Parameters(a): Parameters<RenameProject>) -> CallToolResult {
        self.query(move |store| {
            let id = parse_id(&a.project_id)?;
            store.rename_project_checked(id, &a.name, a.expected_name.as_deref())?;
            project(store, id)
        })
        .await
    }
    #[tool(
        description = "Set, rename or reorder project-specific workflow stages. Removing a used status requires explicitly confirmed affected task IDs. Fixed statuses stay intact.",
        annotations(destructive_hint = true, open_world_hint = false)
    )]
    async fn configure_project_statuses(
        &self,
        Parameters(a): Parameters<Configure>,
    ) -> CallToolResult {
        self.query(move |store| {
            let id = parse_id(&a.project_id)?;
            ensure!(id != INBOX_ID, "请在自建项目中配置状态");
            let edits = a
                .statuses
                .into_iter()
                .map(|s| store::StageEdit {
                    original: s.original,
                    name: s.name,
                })
                .collect::<Vec<_>>();
            let reset = a
                .reset_task_ids
                .iter()
                .map(|s| parse_id(s))
                .collect::<Result<HashSet<_>>>()?;
            store.configure_stages(id, &a.expected_statuses, &edits, &reset)?;
            project(store, id)
        })
        .await
    }
    #[tool(
        description = "Update 1 to 100 tasks in one transaction. Supports scheduling, labels, status, projects, priority and reminders. Each change must include expected_revision.",
        annotations(destructive_hint = true, open_world_hint = false)
    )]
    async fn batch_update_tasks(&self, Parameters(a): Parameters<Batch>) -> CallToolResult {
        self.query(move|store|{
            ensure!((1..=100).contains(&a.changes.len()),"Choose 1 to 100 tasks");
            let mut seen=HashSet::new();
            let changes=a.changes.into_iter().map(|change|{
                let (id,patch)=change.into_change()?;
                ensure!(seen.insert(id)&&patch.expected_revision.is_some(),"Include each task once and provide expected_revision");
                Ok((id,patch))
            }).collect::<Result<Vec<_>>>()?;
            let result=store.update_many(changes)?;
            Ok(json!({"changed":result.len(),"task_ids":result.iter().map(|(id,_)|id.to_string()).collect::<Vec<_>>()}))
        }).await
    }

    #[tool(
        description = "Set manual task order within a single desktop list group. Tasks outside the selection keep their slots.",
        annotations(destructive_hint = true, open_world_hint = false)
    )]
    async fn reorder_tasks(&self, Parameters(a): Parameters<Reorder>) -> CallToolResult {
        self.query(move |store| {
            let ids = a
                .task_ids
                .iter()
                .map(|s| parse_id(s))
                .collect::<Result<Vec<_>>>()?;
            let unique = ids.iter().copied().collect::<HashSet<_>>();
            ensure!(
                (2..=100).contains(&ids.len()) && unique.len() == ids.len(),
                "Provide 2 to 100 unique task IDs"
            );
            let (today, end) = window(None, None)?;
            let snapshot = store.snapshot()?;
            let selected = snapshot
                .tasks
                .iter()
                .filter(|t| unique.contains(&t.id))
                .collect::<Vec<_>>();
            ensure!(selected.len() == ids.len(), "Unknown task ID");
            let section = store::group(selected[0], &today, &end);
            ensure!(
                selected
                    .iter()
                    .all(|t| store::group(t, &today, &end) == section),
                "Tasks must be in the same group"
            );
            let patches =
                store::reorder_group(&snapshot, store::Sort::Manual, &today, &end, section, &ids);
            store.reorder(&patches)?;
            Ok(json!({"task_ids":a.task_ids}))
        })
        .await
    }
    #[tool(
        description = "List existing task labels and their open and total counts. Use update_task or batch_update_tasks to edit labels.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn list_labels(&self) -> CallToolResult {
        self.query(|store| {
            let mut counts = BTreeMap::<String, (usize, usize)>::new();
            for task in store.snapshot()?.tasks {
                for name in &task.fields.labels {
                    let pair = counts.entry(name.clone()).or_default();
                    pair.0 += 1;
                    pair.1 += usize::from(!task.completed());
                }
            }
            let labels = counts
                .into_iter()
                .map(|(name, (total, open))| json!({"name":name,"total":total,"open":open}))
                .collect::<Vec<_>>();
            Ok(json!({"labels":labels}))
        })
        .await
    }

    #[tool(
        description = "Read scheduled tasks for calendar day, week, month or Gantt timeline. Dates are inclusive. Use update_task to move or resize schedules.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn get_schedule(&self, Parameters(a): Parameters<Schedule>) -> CallToolResult {
        self.query(move|store|{
            let (from,through)=window(a.from,a.through)?;
            let project=a.project_id.as_deref().map(parse_id).transpose()?;
            let snapshot=store.snapshot()?;
            let mut rows=vec![];
            for t in &snapshot.tasks{
                if !a.include_completed && t.completed() || project.is_some_and(|id|t.fields.project_id!=id) {continue}
                let due=t.due_day();
                let start=t.fields.start_date.as_deref();
                let Some(end)=due.or(start) else{continue};
                let first=start.unwrap_or(end);
                let include=match a.view {
                    ScheduleView::Calendar=>due.is_some_and(|d|d>=from.as_str() && d<=through.as_str()),
                    ScheduleView::Gantt=>end>=from.as_str() && first<=through.as_str(),
                };
                if include{rows.push((first,end,t));}
            }
            match a.view {
                ScheduleView::Calendar=>rows.sort_by_key(|(_,_,t)|(&t.fields.due,t.id)),
                ScheduleView::Gantt=>rows.sort_by_key(|(start,end,t)|(t.fields.project_id,*start,*end,t.id)),
            }
            let total=rows.len();
            let max=limit(a.limit)?;
            let next=a.offset.saturating_add(max);
            let tasks=rows.into_iter().skip(a.offset).take(max).map(|(first,end,t)|json!({"start":first,"end":end,
                "project":snapshot.projects.iter().find(|p|p.id==t.fields.project_id).map(|p|&p.name),
                "task":task_json(t)})).collect::<Vec<_>>();
            Ok(json!({"from":from,"through":through,"tasks":tasks,"total":total,"next_offset":(next<total).then_some(next)}))
        }).await
    }
    #[tool(
        description = "Summarize open, completed, overdue, due and unscheduled tasks; group by workflow stage and four priority quadrants. Project filter optional.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn get_task_summary(&self, Parameters(a): Parameters<Overview>) -> CallToolResult {
        self.query(move|store|{
            let (from,to)=window(a.from,a.through)?;
            let project=a.project_id.as_deref().map(parse_id).transpose()?;
            let today=Local::now().date_naive().to_string();
            let mut quadrants=[0usize;4];
            let mut stages=BTreeMap::new();
            let(mut done,mut due,mut overdue,mut unscheduled,mut finished)=(0,0,0,0,0);
            let snap=store.snapshot()?;
            for t in &snap.tasks {
                if project.is_some_and(|id|id!=t.fields.project_id){continue}
                *stages.entry(t.status()).or_insert(0)+=1;
                if let Some(ts)=&t.completed_at{
                    done+=1;
                    let day=chrono::DateTime::parse_from_rfc3339(ts)?.with_timezone(&Local).date_naive().to_string();
                    if day>=from && day<=to {finished+=1;}
                    continue;
                }
                quadrants[store::quadrant(t,&today)]+=1;
                match t.due_day(){
                    None=>unscheduled+=1,
                    Some(d)=>{
                        if d<today.as_str(){overdue+=1}
                        if d>=from.as_str() && d<=to.as_str(){due+=1}
                    }
                }
            }
            Ok(json!({"from":from,"through":to,"today":today,"open":quadrants.iter().sum::<usize>(),
                "completed":done,"completed_in_range":finished,"overdue":overdue,"due_in_range":due,
                "unscheduled":unscheduled,"open_by_quadrant":quadrants,"by_status":stages}))
        }).await
    }
    #[tool(
        description = "Search local tasks, projects, memos and habits with one query. Use the matching get tool to read a full item.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn search_all(&self, Parameters(a): Parameters<Search>) -> CallToolResult {
        let path = self.path.clone();
        let memo = self.memo_path.clone();
        self.query(move |store| {
            let query = a.query.trim().to_lowercase();
            ensure!(!query.is_empty(), "Enter a search term");
            let take = limit(Some(a.limit.unwrap_or(10)))?;
            let snap = store.snapshot()?;
            let tasks = snap
                .tasks
                .iter()
                .filter(|t| t.matches_query(&query))
                .take(take)
                .map(|t| json!({"id":t.id.to_string(),"title":t.fields.title,"status":t.status()}))
                .collect::<Vec<_>>();
            let projects = snap
                .projects
                .iter()
                .filter(|p| p.name.to_lowercase().contains(&query))
                .take(take)
                .map(project_json)
                .collect::<Vec<_>>();
            let memos = MemoStore::open(&memo)?
                .page(&query, take as i64, 0)?
                .0
                .into_iter()
                .map(|m| json!({"id":m.id.to_string(),"title":m.title,"preview":m.preview}))
                .collect::<Vec<_>>();
            let habits =
                crate::activity::habits(&crate::activity::open(&path)?, Local::now().date_naive())?
                    .into_iter()
                    .filter(|h| h.name.to_lowercase().contains(&query))
                    .take(take)
                    .map(|h| json!({"id":h.id.to_string(),"name":h.name,"archived":h.archived}))
                    .collect::<Vec<_>>();
            Ok(json!({"tasks":tasks,"projects":projects,"memos":memos,"habits":habits}))
        })
        .await
    }
    #[tool(
        description = "Append text to a memo on a new line. Requires the current revision returned by get_memo.",
        annotations(destructive_hint = false, open_world_hint = false)
    )]
    async fn append_memo(&self, Parameters(a): Parameters<Append>) -> CallToolResult {
        self.query_memos(move |store| {
            ensure!(!a.text.is_empty(), "Text is required");
            let memo = store.get(parse_id(&a.memo_id)?)?;
            ensure!(
                memo.version.revision == a.expected_revision,
                "Memo changed, read again"
            );
            store.append_checked(&memo, &a.text)?;
            Ok(json!({"memo":memo_json(store.get(memo.version.id)?)}))
        })
        .await
    }
    #[tool(
        description = "Permanently delete one explicitly requested memo. Read get_memo and confirm its title before deleting.",
        annotations(destructive_hint = true, open_world_hint = false)
    )]
    async fn delete_memo(&self, Parameters(a): Parameters<MemoChange>) -> CallToolResult {
        self.query_memos(move |store| {
            store.delete(memos::Version {
                id: parse_id(&a.memo_id)?,
                revision: a.expected_revision,
            })?;
            Ok(json!({"deleted":true,"memo_id":a.memo_id}))
        })
        .await
    }
}
