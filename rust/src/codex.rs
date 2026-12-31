//! Status probes use the same CLI as the WeChat adapter. Neither probe asks a model anything.
use crate::wechat::chatgpt;
use serde::Deserialize;
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setup {
    Matched,
    Disabled,
    Other,
    NotFound,
    Unavailable,
    Unknown,
}
#[derive(Clone, Copy, Debug)]
pub struct Probe {
    pub setup: Setup,
    pub logged_in: bool,
}

#[derive(Deserialize)]
struct Server {
    enabled: bool,
    transport: Transport,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Transport {
    Stdio {
        command: String,
        #[serde(default)]
        args: Vec<String>,
    },
    #[serde(other)]
    Other,
}

fn compare(server: Server, database: &Path, program: &Path) -> Setup {
    if !server.enabled {
        return Setup::Disabled;
    }
    let Transport::Stdio { command, args } = server.transport else {
        return Setup::Other;
    };
    if !args.iter().any(|s| s == "--mcp") {
        return Setup::Other;
    }
    let program_ok = Path::new(&command).is_absolute()
        && matches!((Path::new(&command).canonicalize(), program.canonicalize()),
            (Ok(configured), Ok(active)) if configured == active);
    let db = args
        .windows(2)
        .rfind(|a| a[0] == "--database")
        .map(|a| PathBuf::from(&a[1]));
    let path = match db {
        Some(db) if db.is_absolute() => db,
        Some(_) => return Setup::Unknown,
        None => match crate::store::default_database() {
            Ok(db) => db,
            Err(_) => return Setup::Unknown,
        },
    };
    match (path.canonicalize(), database.canonicalize()) {
        (Ok(db), Ok(active)) if db != active => Setup::Other,
        (Ok(_), Ok(_)) if program_ok => Setup::Matched,
        (Ok(_), Ok(_)) if Path::new(&command).is_absolute() => Setup::Other,
        _ => Setup::Unknown,
    }
}

fn configuration(database: &Path, program: &Path) -> Setup {
    let mut child = match chatgpt::command()
        .args(["mcp", "get", "plan", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Setup::Unavailable,
        Err(_) => return Setup::Unknown,
    };
    if chatgpt::wait(&mut child, Duration::from_secs(5), || Ok(())).is_err() {
        return match child.try_wait() {
            Ok(Some(status)) if status.code() == Some(1) => Setup::NotFound,
            _ => Setup::Unknown,
        };
    }
    match child
        .wait_with_output()
        .ok()
        .and_then(|out| serde_json::from_slice::<Server>(&out.stdout).ok())
    {
        Some(server) => compare(server, database, program),
        None => Setup::Unknown,
    }
}

pub fn check(database: &Path, program: &Path) -> Probe {
    let setup = configuration(database, program);
    Probe {
        setup,
        logged_in: setup != Setup::Unavailable && chatgpt::check_login(|| Ok(())).is_ok(),
    }
}

pub fn shell_arg(path: &Path) -> String {
    let value = path.to_string_lossy();
    #[cfg(not(windows))]
    let value = value.replace('\'', "'\"'\"'");
    #[cfg(windows)]
    let value = value.replace('\'', "''");
    format!("'{value}'")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn check_enabled_profile_and_executable_separately() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("a.db");
        let other = dir.path().join("b.db");
        for path in [&db, &other] {
            std::fs::write(path, []).unwrap();
        }
        let exe = std::env::current_exe().unwrap();
        let config = |enabled: bool, path: &Path| Server {
            enabled,
            transport: Transport::Stdio {
                command: exe.to_string_lossy().into_owned(),
                args: vec![
                    "--database".into(),
                    path.to_string_lossy().into_owned(),
                    "--mcp".into(),
                ],
            },
        };
        assert_eq!(compare(config(true, &db), &db, &exe), Setup::Matched);
        assert_eq!(compare(config(false, &db), &db, &exe), Setup::Disabled);
        assert_eq!(compare(config(true, &other), &db, &exe), Setup::Other);
        assert_eq!(compare(config(true, &db), &db, &other), Setup::Other);
        assert_eq!(
            compare(config(true, Path::new("relative.db")), &db, &exe),
            Setup::Unknown
        );
        let mut repeated = config(true, &db);
        let Transport::Stdio { args, .. } = &mut repeated.transport else {
            unreachable!()
        };
        args.extend(["--database".into(), other.to_string_lossy().into_owned()]);
        assert_eq!(compare(repeated, &db, &exe), Setup::Other);
        let unknown: Server =
            serde_json::from_str(r#"{"enabled":true,"transport":{"type":"unrecognized"}}"#)
                .unwrap();
        assert_eq!(compare(unknown, &db, &exe), Setup::Other);
    }
}
