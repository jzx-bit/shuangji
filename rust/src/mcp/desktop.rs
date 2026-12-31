//! Desktop control is stdio-only. Never accept a filesystem path, shell
//! command, credential or external recipient from a tool call.
use super::*;
use crate::{
    backup, links,
    ui::{appearance, shortcuts},
};
use std::fs;

#[derive(Deserialize, schemars::JsonSchema)]
struct Shortcut {
    /// Action key returned by get_desktop_settings.
    action: String,
    /// E.g. Ctrl+Shift+K. Use default to reset or disabled to remove.
    binding: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct Restore {
    /// Local 16-character backup ID from list_local_backups.
    backup_id: String,
    /// Set only after confirming the merge with the user.
    confirm_merge: bool,
}

fn directory(db: &Path, create: bool) -> Result<PathBuf> {
    let path = db.canonicalize()?.with_added_extension("mcp-backups");
    if create {
        let dir = &mut fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            dir.mode(0o700);
        }
        match dir.create(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
    }
    match path.symlink_metadata() {
        Ok(meta) => {
            ensure!(meta.is_dir(), "Invalid local backup directory");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                ensure!(
                    meta.permissions().mode() & 0o077 == 0,
                    "备份目录应仅限当前用户访问"
                );
            }
        }
        Err(e) if !create && e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    Ok(path)
}

fn valid(id: &str) -> bool {
    id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

#[tool_router(router=desktop_tools,vis="pub(super)")]
impl PlanServer {
    #[tool(
        description = "Get desktop theme settings, whether a wallpaper is set, and all keyboard shortcuts. Never returns image data or paths.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn get_desktop_settings(&self) -> CallToolResult {
        blocking_query(||Ok(json!({"appearance":appearance::preferences(None)?,"shortcuts":shortcuts::preferences(None)?}))).await
    }
    #[tool(
        description = "Set desktop theme, base tone (Slate, Ocean, Sand, Iris), accent, illustration, compact mode, motion or existing background transparency. New images must be chosen in the desktop UI.",
        annotations(destructive_hint = true, open_world_hint = false)
    )]
    async fn update_appearance(
        &self,
        Parameters(args): Parameters<appearance::ThemePatch>,
    ) -> CallToolResult {
        blocking_query(move || appearance::preferences(Some(args))).await
    }
    #[tool(
        description = "Assign, reset or disable one desktop keyboard shortcut. Conflicts are rejected.",
        annotations(destructive_hint = true, open_world_hint = false)
    )]
    async fn update_shortcut(&self, Parameters(a): Parameters<Shortcut>) -> CallToolResult {
        blocking_query(move || {
            Ok(json!({"shortcuts":shortcuts::preferences(Some((a.action,a.binding)))?}))
        })
        .await
    }
    #[tool(
        description = "Show active local MCP sessions, loopback addresses and WeChat state for this profile. Never returns keys or account details.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn get_connection_status(&self) -> CallToolResult {
        let db = self.path.clone();
        blocking_query(move||{
            let state=links::current(&db)?;
            let urls=state.http_ports.iter().map(|port|format!("http://127.0.0.1:{port}/mcp")).collect::<Vec<_>>();
            Ok(json!({"codex_sessions":state.codex,"other_stdio_sessions":state.others,"legacy_codex_pipes":state.older_codex,
                "local_http":urls,"wechat":format!("{:?}",state.wechat)}))
        }).await
    }
    #[tool(
        description = "Create a private local JSON backup of projects, tasks and memos using the app's export format. Excludes habits, timer history and account data. Does not push to Git.",
        annotations(destructive_hint = false, open_world_hint = false)
    )]
    async fn create_local_backup(&self) -> CallToolResult {
        let db = self.path.clone();
        blocking_query(move || {
            let id = format!(
                "{:016x}",
                getrandom::u64().map_err(|_| anyhow::anyhow!("无法创建备份编号"))?
            );
            let file = directory(&db, true)?.join(format!("{id}.json"));
            backup::export_file(&db, &file)?;
            Ok(json!({"backup_id":id,"bytes":file.metadata()?.len()}))
        })
        .await
    }
    #[tool(
        description = "List local backups created with create_local_backup for this profile, newest first.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn list_local_backups(&self, Parameters(a): Parameters<Page>) -> CallToolResult {
        let db = self.path.clone();
        blocking_query(move || {
            let mut files = vec![];
            let folder = directory(&db, false)?;
            if folder.try_exists()? {
                for entry in folder.read_dir()? {
                    let entry = entry?;
                    let filename = entry.file_name();
                    let Some(id) = filename
                        .to_str()
                        .and_then(|s| s.strip_suffix(".json"))
                        .filter(|id| valid(id))
                    else {
                        continue;
                    };
                    if !entry.file_type()?.is_file() {
                        continue;
                    }
                    let meta = entry.metadata()?;
                    let ts = chrono::DateTime::<chrono::Local>::from(meta.modified()?);
                    files.push((
                        ts,
                        json!({"backup_id":id,"bytes":meta.len(),"created_at":ts.to_rfc3339()}),
                    ));
                }
            }
            files.sort_by_key(|p| std::cmp::Reverse(p.0));
            paged(
                "backups",
                files.into_iter().map(|(_, v)| v),
                a.limit,
                a.offset,
            )
        })
        .await
    }
    #[tool(
        description = "Merge a previously created local backup after the user's explicit confirmation. Existing data is retained. Never accepts an external path.",
        annotations(destructive_hint = true, open_world_hint = false)
    )]
    async fn import_local_backup(&self, Parameters(a): Parameters<Restore>) -> CallToolResult {
        let db = self.path.clone();
        blocking_query(move || {
            ensure!(a.confirm_merge, "Confirm with the user before merging");
            ensure!(valid(&a.backup_id), "Invalid local backup ID");
            let file = directory(&db, false)?.join(format!("{}.json", a.backup_id));
            ensure!(file.symlink_metadata()?.is_file(), "Not a regular backup");
            let mut options = fs::File::options();
            options.read(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
            }
            let source = options.open(file)?;
            ensure!(source.metadata()?.is_file(), "Invalid backup file");
            let result = backup::import_from(&db, source)?;
            Ok(json!({"projects":result.projects,"tasks":result.tasks,"memos":result.memos}))
        })
        .await
    }
}
