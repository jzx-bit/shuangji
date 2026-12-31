use std::{env, fs::OpenOptions, path::PathBuf};

pub fn data_home() -> Option<PathBuf> {
    user_home("XDG_DATA_HOME", ".local/share")
}

pub fn config_home() -> Option<PathBuf> {
    user_home("XDG_CONFIG_HOME", ".config")
}

fn absolute_path(variable: &str) -> Option<PathBuf> {
    env::var_os(variable)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

#[cfg(not(target_os = "windows"))]
fn user_home(variable: &str, fallback: &str) -> Option<PathBuf> {
    absolute_path(variable).or_else(|| absolute_path("HOME").map(|home| home.join(fallback)))
}

#[cfg(target_os = "windows")]
fn user_home(variable: &str, _fallback: &str) -> Option<PathBuf> {
    absolute_path(variable)
        .or_else(|| absolute_path("LOCALAPPDATA"))
        .or_else(|| absolute_path("USERPROFILE").map(|home| home.join("AppData").join("Local")))
}

pub fn private_file_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
}

/// Keep the established plan.db -> plan.activity.db and plan.memos.db mapping.
/// For custom extensions preserve the whole filename, including the extension,
/// so e.g. work.sqlite and work.db can never share a reminder destination.
pub fn sidecar(database: &std::path::Path, name: &str) -> PathBuf {
    if database
        .extension()
        .is_some_and(|ext| ext == "db" || cfg!(windows) && ext.eq_ignore_ascii_case("db"))
    {
        database.with_extension(format!("{name}.db"))
    } else {
        database.with_added_extension(format!("plan-{name}.sqlite3"))
    }
}

pub fn legacy_warning(database: &std::path::Path) -> Option<String> {
    for name in ["activity", "memos"] {
        let legacy = database.with_extension(format!("{name}.db"));
        let current = sidecar(database, name);
        if legacy != current && legacy.is_file() && !current.exists() {
            return Some(format!(
                "此任务库使用独立的习惯和备忘录文件。旧同名文件 {} 已保留，请确认来源后再迁移到 {}。",
                legacy.display(),
                current.display()
            ));
        }
    }
    None
}

#[test]
fn custom_extension_keeps_independent_sidecars() {
    use std::path::Path;
    for category in ["activity", "memos"] {
        let paths = [
            "work",
            "work.db",
            "work.sqlite",
            "work.sqlite.db",
            "work.txt",
        ]
        .map(|s| sidecar(Path::new(s), category));
        assert_eq!(paths[1], PathBuf::from(format!("work.{category}.db")));
        assert_eq!(
            paths.iter().collect::<std::collections::HashSet<_>>().len(),
            paths.len()
        );
    }
}
