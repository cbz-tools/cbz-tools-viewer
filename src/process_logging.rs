use std::time::SystemTime;
use std::{
    fmt::Debug,
    sync::atomic::{AtomicBool, Ordering},
};

use tracing::{Event, Level, Metadata, field::Visit};
use tracing_subscriber::{
    layer::{Context, Filter, Layer, SubscriberExt},
    registry::LookupSpan,
    util::SubscriberInitExt,
};

static FINAL_WINDOW_TEARDOWN: AtomicBool = AtomicBool::new(false);

pub(crate) fn begin_final_window_teardown() {
    FINAL_WINDOW_TEARDOWN.store(true, Ordering::Release);
}

// Issue #145 / GPUI Kit #3795 temporary workaround for gpui-kit 0.11.0,
// gpui-pre 0.3.14, and gpui-pre-windows 0.3.14; remove after the upstream fix ships.
// During approved final-window teardown, omit only GPUI Windows ERRORs with 0x80070578.
#[derive(Debug)]
struct ShutdownGpuiWindowsErrorFilter;

impl<S> Filter<S> for ShutdownGpuiWindowsErrorFilter
where
    S: tracing::Subscriber + for<'span> LookupSpan<'span>,
{
    fn enabled(&self, _metadata: &Metadata<'_>, _cx: &Context<'_, S>) -> bool {
        true
    }

    fn event_enabled(&self, event: &Event<'_>, _cx: &Context<'_, S>) -> bool {
        if !FINAL_WINDOW_TEARDOWN.load(Ordering::Acquire)
            || event.metadata().level() != &Level::ERROR
        {
            return true;
        }

        let mut visitor = ErrorMessageVisitor::default();
        event.record(&mut visitor);
        let gpui_windows_source = visitor
            .log_file
            .as_deref()
            .is_some_and(is_gpui_windows_source);
        let invalid_window_handle = visitor
            .message
            .as_deref()
            .is_some_and(|message| message.contains("(0x80070578)"));
        !(gpui_windows_source && invalid_window_handle)
    }
}

fn is_gpui_windows_source(file: &str) -> bool {
    let normalized_file = file.replace('\\', "/");
    normalized_file.contains("gpui-pre-windows-0.3.14/src/")
}

#[derive(Default)]
struct ErrorMessageVisitor {
    message: Option<String>,
    log_file: Option<String>,
}

impl Visit for ErrorMessageVisitor {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn Debug) {
        match field.name() {
            "message" => self.message = Some(format!("{value:?}")),
            "log.file" => self.log_file = Some(format!("{value:?}")),
            _ => {}
        }
    }

    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        match field.name() {
            "message" => self.message = Some(value.to_owned()),
            "log.file" => self.log_file = Some(value.to_owned()),
            _ => {}
        }
    }
}

fn cleanup_old_logs_by_prefix(prefix: &str, keep_count: usize) {
    let Ok(entries) = std::fs::read_dir(".") else {
        return;
    };
    let mut logs: Vec<_> = entries
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with(prefix) && name.ends_with(".log"))
        })
        .collect();
    logs.sort_by_key(|entry| {
        entry
            .metadata()
            .and_then(|meta| meta.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH)
    });
    if logs.len() <= keep_count {
        return;
    }
    for entry in &logs[..logs.len() - keep_count] {
        let _ = std::fs::remove_file(entry.path());
    }
}

fn select_log_file_name_from_args(args: &[String]) -> String {
    let mut has_pipe = false;
    let mut first_positional: Option<&str> = None;
    let mut iter = args.iter().skip(1).peekable();
    while let Some(arg) = iter.next() {
        if arg == "--pipe" {
            has_pipe = true;
            let _ = iter.next();
            continue;
        }
        if arg.starts_with("--") {
            let needs_value = matches!(
                arg.as_str(),
                "--viewer-window-x"
                    | "--viewer-window-y"
                    | "--viewer-monitor-x"
                    | "--viewer-monitor-y"
                    | "--viewer-monitor-w"
                    | "--viewer-monitor-h"
                    | "--viewer-start-page"
                    | "--viewer-full-x"
                    | "--viewer-full-y"
                    | "--viewer-full-w"
                    | "--viewer-full-h"
            );
            if needs_value {
                let _ = iter.next();
            }
            continue;
        }
        if first_positional.is_none() {
            first_positional = Some(arg.as_str());
        }
    }
    if has_pipe {
        format!(
            "{}{}.log",
            crate::app_identity::IPC_LOG_PREFIX,
            std::process::id()
        )
    } else if let Some(path) = first_positional {
        if std::path::Path::new(path).is_dir() {
            "cbz-library.log".to_owned()
        } else {
            format!(
                "{}{}.log",
                crate::app_identity::VIEWER_STANDALONE_LOG_PREFIX,
                std::process::id()
            )
        }
    } else {
        "cbz-library.log".to_owned()
    }
}

pub fn initialize(args: &[String]) {
    let log_file_name = select_log_file_name_from_args(args);
    let default_level = if cfg!(debug_assertions) {
        format!("{}=debug", crate::app_identity::LOG_TARGET)
    } else {
        format!("{}=warn", crate::app_identity::LOG_TARGET)
    };
    let env_filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(default_level));
    if log_file_name.starts_with(crate::app_identity::APP_ID) {
        cleanup_old_logs_by_prefix(crate::app_identity::IPC_LOG_PREFIX, 5);
        cleanup_old_logs_by_prefix(crate::app_identity::VIEWER_STANDALONE_LOG_PREFIX, 5);
    }
    match std::fs::File::create(&log_file_name) {
        Ok(log_file) => {
            tracing_subscriber::registry()
                .with(
                    tracing_subscriber::fmt::layer()
                        .with_writer(log_file)
                        .with_filter(env_filter)
                        .with_filter(ShutdownGpuiWindowsErrorFilter),
                )
                .init();
        }
        Err(_) => {
            tracing_subscriber::registry()
                .with(
                    tracing_subscriber::fmt::layer()
                        .with_writer(std::io::stderr)
                        .with_filter(env_filter)
                        .with_filter(ShutdownGpuiWindowsErrorFilter),
                )
                .init();
            eprintln!("failed to create {log_file_name}; fallback to stderr logging");
        }
    }
    tracing::info!(log_file = %log_file_name, "log output initialized");
}
