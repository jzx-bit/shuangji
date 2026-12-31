#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod activity;
mod backup;
mod codex;
mod links;
mod mcp;
mod memos;
mod platform;
mod reminders;
mod store;
mod ui;
mod wechat;
mod worker;

use std::{env, io, path::PathBuf, process::ExitCode, sync::Arc};

use anyhow::{Context, Result, bail};
use eframe::egui;

const APP_NAME: &str = "爽记";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("plan: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let mut database = None;
    let mut serve_mcp = false;
    let mut reminder_worker = false;
    #[cfg(target_os = "linux")]
    let mut push_id: Option<String> = None;
    let mut export_backup = false;
    let mut import_backup = None;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--mcp") => serve_mcp = true,
            Some("--reminder-worker") => reminder_worker = true,
            #[cfg(target_os = "linux")]
            Some("--send-wechat") => {
                push_id = Some(
                    args.next()
                        .and_then(|id| id.into_string().ok())
                        .context("--send-wechat needs a request ID")?,
                )
            }
            Some("--export-backup") => export_backup = true,
            Some("--import-backup") => {
                import_backup = Some(PathBuf::from(
                    args.next()
                        .context("--import-backup needs a JSON file path")?,
                ));
            }
            Some("--database") => {
                database = Some(PathBuf::from(
                    args.next().context("--database needs a path")?,
                ));
            }
            Some("-V" | "--version") => {
                println!("plan {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            Some("-h" | "--help") => {
                println!(
                    "plan [--database PATH] [--mcp | --export-backup | --import-backup FILE]\n\nRun the 爽记 desktop app or MCP server, export a JSON backup to stdout, or merge a backup file."
                );
                #[cfg(target_os = "linux")]
                println!(
                    "--send-wechat REQUEST_ID   Send stdin text to the paired private WeChat chat."
                );
                return Ok(());
            }
            _ => bail!("Unknown argument {:?}", arg),
        }
    }
    let database = match database {
        Some(path) => path,
        None => store::default_database()?,
    };
    if [
        serve_mcp,
        reminder_worker,
        export_backup,
        import_backup.is_some(),
        #[cfg(target_os = "linux")]
        push_id.is_some(),
    ]
    .into_iter()
    .filter(|selected| *selected)
    .count()
        > 1
    {
        bail!("Choose only one operation");
    }
    #[cfg(target_os = "linux")]
    if let Some(request_id) = push_id {
        use std::io::Read;
        let mut text = String::new();
        io::stdin().take(6401).read_to_string(&mut text)?;
        println!(
            "{}",
            wechat::push::Message { text, request_id }.send(&database)?
        );
        return Ok(());
    }
    if export_backup {
        return backup::export(&database, io::stdout().lock());
    }
    if let Some(file) = import_backup {
        println!("{}", backup::import(&database, &file)?);
        return Ok(());
    }
    if reminder_worker {
        return reminders::runtime::after_close(database, None);
    }
    if serve_mcp {
        return mcp::run(&database);
    }

    let icon = Arc::new(
        eframe::icon_data::from_png_bytes(include_bytes!("../assets/plan-logo.png"))
            .context("无法加载爽记图标")?,
    );
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Glow,
        viewport: egui::ViewportBuilder::default()
            .with_app_id("io.github.jzxbit.plan")
            .with_icon(icon.clone())
            .with_title(APP_NAME)
            .with_decorations(false)
            .with_inner_size([1520.0, 960.0])
            .with_min_inner_size([835.0, 560.0]),
        ..eframe::NativeOptions::default()
    };
    let (on_close, closed) = std::sync::mpsc::channel();
    let background = database.clone();
    eframe::run_native(
        APP_NAME,
        options,
        Box::new(move |creation| {
            Ok(Box::new(ui::PlanApp::new(
                &creation.egui_ctx,
                database,
                &icon,
                on_close,
            )?))
        }),
    )
    .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    if let Ok(session) = closed.try_recv() {
        if session.is_some() {
            // The paired account must never leave this process.
            #[cfg(all(target_os = "linux", target_env = "gnu"))]
            // SAFETY: malloc_trim takes no pointers and is thread-safe in glibc.
            unsafe {
                libc::malloc_trim(0);
            }
            reminders::runtime::after_close(background, session)?;
        } else {
            reminders::runtime::restart_lightweight(&background)?;
        }
    }
    Ok(())
}
