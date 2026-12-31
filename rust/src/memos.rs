use std::{
    fs, io,
    ops::Range,
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use chrono::Utc;
use eframe::egui::{self, TextBuffer};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Version {
    pub id: i64,
    pub revision: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Text {
    pub title: String,
    pub body: Body,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Body(Arc<String>);

impl Body {
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl From<String> for Body {
    fn from(text: String) -> Self {
        Self(Arc::new(text))
    }
}

impl TextBuffer for Body {
    fn is_mutable(&self) -> bool {
        true
    }

    fn as_str(&self) -> &str {
        self.as_str()
    }

    fn insert_text(&mut self, text: &str, char_index: usize) -> usize {
        <String as TextBuffer>::insert_text(Arc::make_mut(&mut self.0), text, char_index)
    }

    fn delete_char_range(&mut self, char_range: Range<usize>) {
        <String as TextBuffer>::delete_char_range(Arc::make_mut(&mut self.0), char_range);
    }

    fn clear(&mut self) {
        *self = Self::default();
    }

    fn replace_with(&mut self, text: &str) {
        *self = text.to_owned().into();
    }

    fn type_id(&self) -> std::any::TypeId {
        std::any::TypeId::of::<Self>()
    }
}

pub struct Memo {
    pub version: Version,
    pub text: Text,
    pub updated_at: String,
}

pub struct Summary {
    pub id: i64,
    pub title: String,
    pub preview: String,
    pub updated_at: String,
}

pub enum Request {
    List(String),
    Find(String),
    Open(i64),
    Refresh(Version),
    Save(Option<Version>, Text),
    Delete(Version),
}

pub enum Event {
    Listed(String, Result<Vec<Summary>, String>),
    Found(String, Result<Vec<Summary>, String>),
    Opened(i64, Result<Memo, String>),
    Refreshed(Version, Result<Option<Memo>, String>),
    ExternalChange,
    Saved(Result<Memo, String>),
    Deleted(Result<(), String>),
    Unavailable(String),
}

pub struct Worker {
    pub requests: Sender<Request>,
    pub events: Receiver<Event>,
}

pub fn database_for(task_database: &Path) -> PathBuf {
    crate::platform::sidecar(task_database, "memos")
}

pub fn start_worker(path: PathBuf, ctx: egui::Context) -> io::Result<Worker> {
    let (requests, input) = mpsc::channel();
    let (output, events) = mpsc::channel();
    thread::Builder::new()
        .name("plan-memos".into())
        .spawn(move || {
            let emit = |event| {
                let sent = output.send(event).is_ok();
                ctx.request_repaint();
                sent
            };
            let mut store = match MemoStore::open(&path) {
                Ok(store) => store,
                Err(error) => {
                    emit(Event::Unavailable(format!("无法打开备忘录（{error:#}）")));
                    return;
                }
            };
            let mut version = store.data_version().ok();
            loop {
                let request = match input.recv_timeout(Duration::from_secs(1)) {
                    Ok(request) => request,
                    Err(RecvTimeoutError::Timeout) => {
                        if let Ok(latest) = store.data_version()
                            && version != Some(latest)
                        {
                            version = Some(latest);
                            if !emit(Event::ExternalChange) {
                                return;
                            }
                        }
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                };
                let event = match request {
                    Request::Find(query) => {
                        let result = list_summaries(&store.0, &query, -1, 0, true)
                            .map_err(|e| e.to_string());
                        Event::Found(query, result)
                    }
                    Request::List(query) => {
                        let result = list_summaries(&store.0, &query, -1, 0, true)
                            .map_err(|error| error.to_string());
                        Event::Listed(query, result)
                    }
                    Request::Open(id) => {
                        Event::Opened(id, store.get(id).map_err(|error| error.to_string()))
                    }
                    Request::Refresh(version) => Event::Refreshed(
                        version,
                        store
                            .read(version.id, Some(version.revision))
                            .map_err(|error| error.to_string()),
                    ),
                    Request::Save(version, text) => {
                        Event::Saved(store.save(version, text).map_err(|error| error.to_string()))
                    }
                    Request::Delete(version) => {
                        Event::Deleted(store.delete(version).map_err(|error| error.to_string()))
                    }
                };
                if !emit(event) {
                    return;
                }
            }
        })?;
    Ok(Worker { requests, events })
}

pub struct MemoStore(Connection);

impl MemoStore {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent)?;
        }
        match crate::platform::private_file_options().open(path) {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
        let mut connection = Connection::open(path)?;
        connection.busy_timeout(Duration::from_secs(5))?;
        let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
        ensure!(version <= 1, "备忘录数据库需要更新版本的爽记");
        if version == 0 {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let version: i64 =
                transaction.pragma_query_value(None, "user_version", |row| row.get(0))?;
            if version == 0 {
                transaction.execute_batch(
                    "CREATE TABLE memos (
                       id INTEGER PRIMARY KEY AUTOINCREMENT,
                       title TEXT NOT NULL,
                       body TEXT NOT NULL,
                       updated_at TEXT NOT NULL,
                       revision INTEGER NOT NULL DEFAULT 1
                     );
                     PRAGMA user_version = 1;",
                )?;
            } else {
                ensure!(version == 1, "备忘录数据库需要更新版本的爽记");
            }
            transaction.commit()?;
        }
        Ok(Self(connection))
    }

    fn data_version(&self) -> Result<i64> {
        Ok(self
            .0
            .pragma_query_value(None, "data_version", |row| row.get(0))?)
    }

    pub fn page(&mut self, query: &str, limit: i64, offset: i64) -> Result<(Vec<Summary>, i64)> {
        let transaction = self.0.transaction()?;
        let total = transaction.query_row(
            &format!("SELECT count(*) FROM memos WHERE {MEMO_QUERY}"),
            [query.trim()],
            |row| row.get(0),
        )?;
        let items = list_summaries(&transaction, query, limit, offset, false)?;
        Ok((items, total))
    }

    pub fn get(&self, id: i64) -> Result<Memo> {
        self.read(id, None)?.context("找不到这条备忘录")
    }

    fn read(&self, id: i64, previous_revision: Option<i64>) -> Result<Option<Memo>> {
        Ok(self
            .0
            .query_row(
                "SELECT id, title, body, revision, updated_at FROM memos
                 WHERE id = ?1 AND (?2 IS NULL OR revision <> ?2)",
                params![id, previous_revision],
                |row| {
                    Ok(Memo {
                        version: Version {
                            id: row.get(0)?,
                            revision: row.get(3)?,
                        },
                        text: Text {
                            title: row.get(1)?,
                            body: row.get::<_, String>(2)?.into(),
                        },
                        updated_at: row.get(4)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn save(&mut self, version: Option<Version>, text: Text) -> Result<Memo> {
        let now = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Nanos, true);
        match version {
            Some(version) => {
                let changed = self.0.execute(
                    "UPDATE memos SET title = ?1, body = ?2, updated_at = ?3, revision = revision + 1
                     WHERE id = ?4 AND revision = ?5",
                    params![text.title, text.body.as_str(), now, version.id, version.revision],
                )?;
                ensure!(changed == 1, "这条备忘录已在别处更新或删除");
                Ok(Memo {
                    version: Version {
                        revision: version.revision + 1,
                        ..version
                    },
                    text,
                    updated_at: now,
                })
            }
            None => {
                self.0.execute(
                    "INSERT INTO memos (title, body, updated_at) VALUES (?1, ?2, ?3)",
                    params![text.title, text.body.as_str(), now],
                )?;
                Ok(Memo {
                    version: Version {
                        id: self.0.last_insert_rowid(),
                        revision: 1,
                    },
                    text,
                    updated_at: now,
                })
            }
        }
    }

    pub(crate) fn append_checked(&self, before: &Memo, addition: &str) -> Result<()> {
        let now = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Nanos, true);
        let changed = self.0.execute(
            "UPDATE memos SET body = body || char(10) || ?1, updated_at = ?2, revision = revision + 1
             WHERE id = ?3 AND revision = ?4 AND updated_at = ?5 AND title = ?6 AND body = ?7",
            params![addition, now, before.version.id, before.version.revision, before.updated_at,
                before.text.title, before.text.body.as_str()],
        )?;
        ensure!(changed == 1, "这条备忘录已在别处更新或删除");
        Ok(())
    }

    pub(crate) fn delete(&self, version: Version) -> Result<()> {
        let changed = self.0.execute(
            "DELETE FROM memos WHERE id = ?1 AND revision = ?2",
            params![version.id, version.revision],
        )?;
        ensure!(changed == 1, "这条备忘录已在别处更新或删除");
        Ok(())
    }
}

const MEMO_QUERY: &str =
    "?1 = '' OR instr(lower(title), lower(?1)) > 0 OR instr(lower(body), lower(?1)) > 0";

fn list_summaries(
    connection: &Connection,
    query: &str,
    limit: i64,
    offset: i64,
    near_match: bool,
) -> Result<Vec<Summary>> {
    let preview = if near_match && !query.trim().is_empty() {
        "substr(body, max(1, instr(lower(body), lower(?1)) - 16), 160)"
    } else {
        "substr(ltrim(body, char(9) || char(10) || char(13) || ' '), 1, 160)"
    };
    let mut statement = connection.prepare(&format!(
        "SELECT id, title, {preview}, updated_at
         FROM memos WHERE {MEMO_QUERY} ORDER BY updated_at DESC, id DESC LIMIT ?2 OFFSET ?3"
    ))?;
    Ok(statement
        .query_map(params![query.trim(), limit, offset], |row| {
            Ok(Summary {
                id: row.get(0)?,
                title: row.get(1)?,
                preview: row.get(2)?,
                updated_at: row.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_search_previews_the_match_but_mcp_keeps_the_intro() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut db = MemoStore::open(&temp.path().join("example.db"))?;
        db.save(
            None,
            Text {
                title: "周会".into(),
                body: format!("{}\n项目 PROJECT", "资料".repeat(250)).into(),
            },
        )?;
        let found = list_summaries(&db.0, "project", -1, 0, true)?;
        assert!(found[0].preview.contains("PROJECT"));
        assert!(!db.page("project", 10, 0)?.0[0].preview.contains("PROJECT"));
        Ok(())
    }

    #[test]
    fn a_memo_draft_shares_body_storage_until_a_unicode_edit() {
        let saved: Body = "你好\nworld".to_owned().into();
        let mut draft = saved.clone();
        assert!(Arc::ptr_eq(&saved.0, &draft.0));
        assert_eq!(draft.insert_text("呀", 2), 1);
        draft.delete_char_range(0..1);
        assert_eq!(draft.as_str(), "好呀\nworld");
        assert_eq!(saved.as_str(), "你好\nworld");
    }

    #[test]
    fn preserves_multiline_text_and_rejects_stale_edits() -> Result<()> {
        let connection = Connection::open_in_memory()?;
        connection.execute_batch(
            "CREATE TABLE memos (id INTEGER PRIMARY KEY AUTOINCREMENT, title TEXT NOT NULL,
              body TEXT NOT NULL, updated_at TEXT NOT NULL, revision INTEGER NOT NULL DEFAULT 1);",
        )?;
        let mut store = MemoStore(connection);
        let first = store.save(
            None,
            Text {
                title: "备忘".into(),
                body: "  curl 示例\n第二行\n".to_owned().into(),
            },
        )?;
        let (summaries, total) = store.page("CURL", 1, 0)?;
        assert_eq!(total, 1);
        assert_eq!(summaries[0].id, first.version.id);
        assert_eq!(store.get(first.version.id)?.text, first.text);
        let updated = store.save(
            Some(first.version),
            Text {
                title: String::new(),
                body: "已修改\n".to_owned().into(),
            },
        )?;
        assert!(store.save(Some(first.version), first.text).is_err());
        assert!(store.delete(first.version).is_err());
        assert_eq!(
            store.get(updated.version.id)?.text.body.as_str(),
            "已修改\n"
        );
        store.delete(updated.version)?;
        assert!(store.page("", 1, 0)?.0.is_empty());
        Ok(())
    }
}
