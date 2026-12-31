//! Per-profile connection signals contain no messages, credentials or task data.
//! The OS releases the lock on exit, even when a client dies without saying goodbye.
use eframe::egui::Context;
use std::{
    fs::{self, File, TryLockError},
    io,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender},
    time::Duration,
};
use tempfile::NamedTempFile;

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Kind {
    Codex,
    Client,
    Http(u16),
    Reminder,
    WeChat,
    Retrying,
}
impl Kind {
    pub fn client(name: &str) -> Self {
        if name
            .split(['-', '_', ' '])
            .next()
            .is_some_and(|s| s.eq_ignore_ascii_case("codex"))
        {
            Self::Codex
        } else {
            Self::Client
        }
    }
    fn key(self) -> String {
        match self {
            Self::Codex => "codex".into(),
            Self::Client => "client".into(),
            Self::WeChat => "wechat".into(),
            Self::Reminder => "reminder".into(),
            Self::Retrying => "retry".into(),
            Self::Http(port) => format!("http{port}"),
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        match key {
            "codex" => Some(Self::Codex),
            "client" => Some(Self::Client),
            "wechat" => Some(Self::WeChat),
            "reminder" => Some(Self::Reminder),
            "retry" => Some(Self::Retrying),
            _ => key
                .strip_prefix("http")?
                .parse::<u16>()
                .ok()
                .filter(|p| *p >= 1024)
                .map(Self::Http),
        }
    }
}

fn directory(database: &Path) -> io::Result<PathBuf> {
    Ok(database.canonicalize()?.with_added_extension("sessions"))
}

pub fn register(database: &Path, kind: Kind) -> io::Result<NamedTempFile> {
    let dir = directory(database)?;
    let builder = &mut fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.create(&dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists && dir.symlink_metadata()?.is_dir() => {}
        Err(e) => return Err(e),
    }
    let signal = tempfile::Builder::new()
        .prefix(&format!("{}-{}-", kind.key(), std::process::id()))
        .tempfile_in(dir)?;
    signal.as_file().try_lock()?;
    Ok(signal)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WeChat {
    #[default]
    None,
    Online,
    Reminder,
    Retrying,
    Connecting,
    #[cfg(target_os = "linux")]
    Legacy,
}

#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct Sessions {
    pub http_ports: Vec<u16>,
    pub codex: usize,
    pub others: usize,
    pub older_codex: usize,
    pub wechat: WeChat,
}

fn scan(database: &Path, registered: &mut std::collections::HashSet<u32>) -> io::Result<Sessions> {
    let mut state = Sessions::default();
    let dir = directory(database)?;
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(state),
        Err(e) => return Err(e),
    };
    for item in entries {
        let entry = item?;
        let file_name = entry.file_name();
        let Some((tag, owner)) = file_name.to_str().and_then(|s| s.split_once('-')) else {
            continue;
        };
        let Some(pid) = owner
            .split_once('-')
            .and_then(|(pid, _)| pid.parse::<u32>().ok())
        else {
            continue;
        };
        let Some(kind) = Kind::from_key(tag) else {
            continue;
        };
        if !matches!(kind, Kind::Client | Kind::Codex) && pid == std::process::id() {
            continue;
        }
        match entry.file_type() {
            Ok(t) if t.is_file() => {}
            Ok(_) => continue,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        }
        let file = match File::open(entry.path()) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        match file.try_lock_shared() {
            Ok(()) => continue,
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(e)) => return Err(e),
        }
        registered.insert(pid);
        match kind {
            Kind::Codex => state.codex += 1,
            Kind::Client => state.others += 1,
            Kind::Http(port) => state.http_ports.push(port),
            Kind::WeChat => state.wechat = WeChat::Online,
            Kind::Reminder if state.wechat != WeChat::Online => state.wechat = WeChat::Reminder,
            Kind::Reminder => {}
            Kind::Retrying if state.wechat == WeChat::None => state.wechat = WeChat::Retrying,
            Kind::Retrying => {}
        }
    }
    state.http_ports.sort_unstable();
    Ok(state)
}

// Already-running 0.9.1 clients can't publish a handshake marker. Discover only
// earlier Plan processes using the same database. Never read their pipe contents.
#[cfg(target_os = "linux")]
mod legacy {
    use super::*;
    use std::os::unix::fs::{FileTypeExt, MetadataExt};

    pub struct Older {
        folder: PathBuf,
        pub pid: u32,
        target: PathBuf,
        codex: bool,
    }

    pub fn find(database: &Path) -> io::Result<Vec<Older>> {
        let target = database.canonicalize()?;
        let executable = std::env::current_exe()?;
        let uid = fs::metadata("/proc/self")?.uid();
        let mut result = vec![];
        for entry in fs::read_dir("/proc")? {
            let entry = entry?;
            if !entry
                .file_name()
                .as_encoded_bytes()
                .iter()
                .all(u8::is_ascii_digit)
            {
                continue;
            }
            let pid = entry.path();
            let Some(exe) = fs::read_link(pid.join("exe")).ok() else {
                continue;
            };
            let Some(exe) = exe
                .as_os_str()
                .as_encoded_bytes()
                .strip_suffix(b" (deleted)")
            else {
                continue;
            };
            if exe != executable.as_os_str().as_encoded_bytes()
                || !entry.metadata().is_ok_and(|m| m.uid() == uid)
            {
                continue;
            }
            if !same_database(&pid, &target) {
                continue;
            }
            let codex = fs::read(pid.join("cmdline"))
                .is_ok_and(|bytes| bytes.split(|b| *b == 0).any(|s| s == b"--mcp"));
            let older = Older {
                pid: entry
                    .file_name()
                    .to_string_lossy()
                    .parse()
                    .expect("proc pid"),
                folder: pid,
                target: target.clone(),
                codex,
            };
            if older.active() {
                result.push(older);
            }
        }
        Ok(result)
    }
    fn same_database(pid: &Path, target: &Path) -> bool {
        fs::read_dir(pid.join("fd")).is_ok_and(|fds| {
            fds.flatten()
                .any(|f| fs::read_link(f.path()).is_ok_and(|p| p == target))
        })
    }

    impl Older {
        pub fn active(&self) -> bool {
            if !same_database(&self.folder, &self.target) {
                return false;
            }
            if self.codex {
                let Ok(stat) = fs::read_to_string(self.folder.join("stat")) else {
                    return false;
                };
                let Some(parent) = stat
                    .rsplit_once(") ")
                    .and_then(|(_, s)| s.split_whitespace().nth(1))
                else {
                    return false;
                };
                fs::read_to_string(format!("/proc/{parent}/comm"))
                    .is_ok_and(|c| c.trim() == "codex")
                    && [0, 1].into_iter().all(|fd| {
                        fs::metadata(self.folder.join(format!("fd/{fd}")))
                            .is_ok_and(|m| m.file_type().is_fifo())
                    })
            } else {
                fs::read_dir(self.folder.join("task")).is_ok_and(|entries| {
                    entries.flatten().any(|t| {
                        fs::read_to_string(t.path().join("comm"))
                            .is_ok_and(|n| n.trim() == "plan-weixin")
                    })
                })
            }
        }
        pub fn add_to(&self, state: &mut Sessions) {
            if self.codex {
                state.older_codex += 1;
            } else if state.wechat == WeChat::None {
                state.wechat = WeChat::Legacy;
            }
        }
    }
}

pub fn current(database: &Path) -> io::Result<Sessions> {
    let mut registered = std::collections::HashSet::new();
    let sessions = scan(database, &mut registered)?;
    #[cfg(target_os = "linux")]
    let mut sessions = sessions;
    #[cfg(target_os = "linux")]
    for item in legacy::find(database)? {
        if !registered.contains(&item.pid) {
            item.add_to(&mut sessions);
        }
    }
    Ok(sessions)
}

pub type Monitor = (Sender<()>, Receiver<Result<Sessions, String>>);
pub fn monitor(ctx: Context, database: PathBuf) -> io::Result<Monitor> {
    let (refresh, rx) = mpsc::channel();
    let (send, updates) = mpsc::channel();
    std::thread::Builder::new()
        .name("plan-connections".into())
        .spawn(move || {
            let mut previous = None;
            #[cfg(target_os = "linux")]
            let mut older = None;
            loop {
                let result = (|| -> io::Result<Sessions> {
                    let mut registered = std::collections::HashSet::new();
                    let current = scan(&database, &mut registered)?;
                    #[cfg(target_os = "linux")]
                    {
                        let mut current = current;
                        let items = match &mut older {
                            Some(items) => items,
                            None => older.insert(legacy::find(&database)?),
                        };
                        items.retain(|item| !registered.contains(&item.pid) && item.active());
                        for item in items {
                            item.add_to(&mut current);
                        }
                        Ok(current)
                    }
                    #[cfg(not(target_os = "linux"))]
                    Ok(current)
                })()
                .map_err(|e| format!("连接状态读取失败 · {e}"));
                if previous.as_ref() != Some(&result) {
                    if send.send(result.clone()).is_err() {
                        return;
                    }
                    previous = Some(result);
                    ctx.request_repaint();
                }
                if let Err(mpsc::RecvTimeoutError::Disconnected) =
                    rx.recv_timeout(Duration::from_secs(3))
                {
                    break;
                }
            }
        })?;
    Ok((refresh, updates))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_locked_marker_for_this_profile_is_live() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let db = dir.path().join("one.db");
        let other = dir.path().join("two.db");
        fs::write(&db, [])?;
        fs::write(&other, [])?;
        let codex = register(&db, Kind::client("codex-mcp-client"))?;
        let client = register(&db, Kind::client("other-codex"))?;
        let _unrelated = register(&other, Kind::Codex)?;
        let _mine = register(&db, Kind::WeChat)?;
        let read = || scan(&db, &mut Default::default());
        assert_eq!(
            read()?,
            Sessions {
                codex: 1,
                others: 1,
                ..Default::default()
            }
        );
        // A crash can leave the file behind, but the OS drops its lock.
        drop(codex.into_temp_path().keep().unwrap());
        drop(client);
        assert_eq!(read()?, Sessions::default());
        let http = File::create(directory(&db)?.join("http37129-0-test"))?;
        http.try_lock()?;
        assert_eq!(read()?.http_ports, vec![37129]);
        drop(http);
        let retry = File::create(directory(&db)?.join("retry-0-test"))?;
        retry.try_lock()?;
        assert_eq!(read()?.wechat, WeChat::Retrying);
        let paired = File::create(directory(&db)?.join("wechat-0-test"))?;
        paired.try_lock()?;
        assert_eq!(read()?.wechat, WeChat::Online);
        drop(paired);
        drop(retry);
        assert_eq!(read()?.wechat, WeChat::None);
        Ok(())
    }
}
