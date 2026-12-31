use super::*;
use crate::{links, wechat};
use eframe::egui;
use std::{
    fs::{File, TryLockError},
    io,
    path::PathBuf,
    sync::mpsc::{self, Receiver, Sender},
    time::Duration,
};

#[derive(Clone, PartialEq)]
pub struct Report {
    pub notices: Vec<Notice>,
    pub unread: usize,
    pub settings: Settings,
    pub timer: Option<activity::Timer>,
    pub upcoming: Vec<Due>,
    pub activity_epoch: i64,
}

pub struct Monitor {
    pub refresh: Sender<()>,
    pub updates: Receiver<Result<Report, String>>,
}

fn report(db: &Connection, now: DateTime<Local>) -> Result<Report> {
    let settings = Settings::load(db)?;
    let mut future = preview(db, &settings, now, 24)?;
    future.truncate(5);
    Ok(Report {
        notices: inbox(db, 60, 0)?,
        unread: db.query_row(
            "SELECT count(*) FROM active_alerts WHERE NOT seen",
            [],
            |r| r.get(0),
        )?,
        timer: activity::Timer::load(db)?,
        activity_epoch: db.pragma_query_value(None, "data_version", |r| r.get(0))?,
        upcoming: future,
        settings,
    })
}

pub fn retry_busy<T>(mut op: impl FnMut() -> Result<T>) -> Result<T> {
    for delay in [50, 150, 350] {
        match op() {
            Err(e)
                if e.downcast_ref::<rusqlite::Error>()
                    .and_then(|e| e.sqlite_error_code())
                    .is_some_and(|code| {
                        matches!(
                            code,
                            rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
                        )
                    }) =>
            {
                std::thread::sleep(Duration::from_millis(delay))
            }
            result => return result,
        }
    }
    op()
}

fn open_ready(path: &Path) -> Result<Connection> {
    drop(Store::open(path)?);
    open(path)
}

// A window watches commits by other desktop/MCP processes. The database claim
// is atomic, so the previous background instance and a new window can overlap.
pub fn watch(ctx: &egui::Context, path: &Path) -> io::Result<Monitor> {
    let (refresh, requests) = mpsc::channel();
    let (send, updates) = mpsc::channel();
    let path = path.to_owned();
    let ctx = ctx.clone();
    std::thread::Builder::new()
        .name("plan-notices".into())
        .spawn(move || {
            let mut database = None;
            let mut last = None;
            let mut previous = None;
            let mut force = true;
            loop {
                let result = (|| -> Result<Option<Report>> {
                    let db = match &mut database {
                        Some(db) => db,
                        None => database.insert(open_ready(&path)?),
                    };
                    let now = Local::now();
                    let current = (
                        db.query_row("PRAGMA data_version", [], |r| r.get::<_, i64>(0))?,
                        db.query_row("PRAGMA agenda.data_version", [], |r| r.get::<_, i64>(0))?,
                        now.timestamp().div_euclid(5),
                    );
                    let finished = activity::Timer::load(db)?
                        .and_then(|t| t.deadline())
                        .is_some_and(|d| d <= now.timestamp_millis());
                    if !force && last == Some(current) && !finished {
                        return Ok(None);
                    }
                    run_desktop(db, now, false)?;
                    last = Some(current);
                    report(db, now).map(Some)
                })();
                let event = match result {
                    Ok(value) => value.map(Ok),
                    Err(error) => {
                        last = None;
                        database = None;
                        Some(Err(format!("{error:#}")))
                    }
                };
                if let Some(event) = event
                    && (previous.as_ref() != Some(&event) || force)
                {
                    let duplicate = event.clone();
                    if send.send(event).is_err() {
                        break;
                    }
                    previous = Some(duplicate);
                    ctx.request_repaint();
                }
                force = match requests.recv_timeout(Duration::from_secs(1)) {
                    Ok(()) => true,
                    Err(mpsc::RecvTimeoutError::Timeout) => false,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        })?;
    Ok(Monitor { refresh, updates })
}

fn leader(path: &Path) -> Result<Option<File>> {
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .read(true)
        .open(path.with_added_extension("reminder.lock"))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e.into()),
    }
}

/// Start fresh without the GL renderer, fonts, wallpaper, or any desktop worker.
/// On Unix exec keeps the launcher's PID and avoids a parent/child handoff.
pub fn restart_lightweight(path: &Path) -> Result<()> {
    use std::process::{Command, Stdio};
    #[cfg(target_os = "linux")]
    let mut command = Command::new("/proc/self/exe");
    #[cfg(not(target_os = "linux"))]
    let mut command = Command::new(std::env::current_exe()?);
    command
        .arg("--database")
        .arg(path)
        .arg("--reminder-worker")
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(command.exec().into())
    }
    #[cfg(not(unix))]
    {
        command.spawn()?;
        Ok(())
    }
}

pub fn after_close(path: PathBuf, mut link: Option<wechat::Link>) -> Result<()> {
    let mut db = retry_busy(|| open_ready(&path))?;
    let mut lock = None;
    let mut signal = None;
    let mut failures = 0;
    loop {
        let settings = retry_busy(|| Settings::load(&db))?;
        if !settings.background {
            return Ok(());
        }
        if let Some(session) = &mut link {
            let kind = if settings.wechat_session.as_deref() == Some(session.session_id.as_str()) {
                session.background_state()
            } else {
                None
            };
            if let Some(kind) = kind {
                if signal.as_ref().map(|(k, _)| *k) != Some(kind) {
                    signal = Some((kind, links::register(&path, kind)?));
                }
            } else {
                link = None;
                signal = None;
            }
        }
        if lock.is_none() {
            lock = leader(&path)?;
            if lock.is_none() && link.is_none() {
                return Ok(());
            }
        }
        if lock.is_some() {
            match run_desktop(&mut db, Local::now(), true) {
                Ok(()) => failures = 0,
                Err(e) => {
                    eprintln!("后台提醒检查失败 · {e:#}");
                    failures += 1;
                    if failures == 6 {
                        return Err(e);
                    }
                }
            }
        }
        // Wake on minute boundaries even when polling started mid-minute.
        let until_minute = 60_000 - Local::now().timestamp_millis().rem_euclid(60_000);
        std::thread::sleep(Duration::from_millis(until_minute.min(3000) as u64));
    }
}
