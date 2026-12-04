use super::*;
use anyhow::Context as _;
#[derive(Clone, Copy, Default)]
pub(super) struct ViewerLaunchGeometry {
    pub(super) window_pos: Option<[f32; 2]>,
    pub(super) monitor_rect: Option<[f32; 4]>,
    pub(super) fullscreen_target: Option<[f32; 4]>,
}

pub(super) struct ViewerProcessLaunch {
    pub(super) path: PathBuf,
    pub(super) status_path: PathBuf,
    pub(super) start_page: Option<u32>,
    pub(super) snapshot_only: bool,
    pub(super) connect_library: bool,
    pub(super) ipc_initial_path: Option<PathBuf>,
    pub(super) image_order_snapshot: Option<ImageOrderSnapshot>,
    pub(super) geometry: ViewerLaunchGeometry,
    pub(super) confirm_open: bool,
    pub(super) error_context: &'static str,
    pub(super) resources: PerformanceResources,
    pub(super) app_settings: AppSettings,
    pub(super) settings_revision: Option<(SystemTime, u64)>,
}

// Run from the background executor: Windows Command::spawn can re-enter the
// message loop while creating a process, which is unsafe during an AppCell borrow.
pub(super) fn open_viewer_process_sync(
    launch_args: ViewerProcessLaunch,
    ipc_tx: mpsc::Sender<LibraryIpcRequest>,
    navigation_snapshot: crate::gpui_port::library_model::NavigationSnapshotReader,
) -> Result<()> {
    let server = launch_args
        .connect_library
        .then(create_library_server)
        .transpose()?;
    let current_exe = std::env::current_exe()?;
    let settings = if AppSettings::settings_file_revision() == launch_args.settings_revision {
        launch_args.app_settings.clone()
    } else {
        AppSettings::load_with_resources(&launch_args.resources)
    };
    let mut command = std::process::Command::new(current_exe);
    command.arg(&launch_args.path);
    if let Some((_, pipe)) = server.as_ref() {
        command.arg("--pipe").arg(pipe);
    }
    if let Some(start_page) = launch_args.start_page {
        command
            .arg("--viewer-start-page")
            .arg(start_page.to_string());
    }
    if launch_args.snapshot_only {
        command.arg("--viewer-snapshot-only-ipc");
    }
    if settings.viewer_open_mode == crate::domain::app_settings::ViewerOpenMode::Fullscreen {
        command.arg("--fullscreen");
        if let Some([x, y, width, height]) = launch_args.geometry.fullscreen_target {
            command
                .arg("--viewer-full-x")
                .arg(x.to_string())
                .arg("--viewer-full-y")
                .arg(y.to_string())
                .arg("--viewer-full-w")
                .arg(width.to_string())
                .arg("--viewer-full-h")
                .arg(height.to_string());
        }
    } else {
        if let Some([x, y]) = launch_args.geometry.window_pos {
            command
                .arg("--viewer-window-x")
                .arg(x.to_string())
                .arg("--viewer-window-y")
                .arg(y.to_string());
        }
        if let Some([x, y, width, height]) = launch_args.geometry.monitor_rect {
            command
                .arg("--viewer-monitor-x")
                .arg(x.to_string())
                .arg("--viewer-monitor-y")
                .arg(y.to_string())
                .arg("--viewer-monitor-w")
                .arg(width.to_string())
                .arg("--viewer-monitor-h")
                .arg(height.to_string());
        }
    }
    // The shared Original parser infers ViewerLibrary from the path and pipe.
    let (startup_tx, startup_rx) = if launch_args.confirm_open {
        let (tx, rx) = mpsc::channel::<Result<()>>();
        (Some(tx), Some(rx))
    } else {
        (None, None)
    };
    let mut child = command.spawn()?;
    let viewer_pid = child.id();
    let exit_notice = startup_tx.clone();
    let waiter = std::thread::Builder::new()
        .name("viewer-process-wait".into())
        .spawn(move || {
            let status = child.wait();
            if let Some(notice) = exit_notice {
                let error = match status {
                    Ok(status) => {
                        anyhow::anyhow!("Viewer exited before confirming startup ({status})")
                    }
                    Err(error) => error.into(),
                };
                let _ = notice.send(Err(error));
            }
        });
    if launch_args.confirm_open {
        waiter?;
    }
    if let Some((server, _)) = server {
        start_library_server(
            server,
            viewer_pid,
            launch_args
                .ipc_initial_path
                .as_deref()
                .unwrap_or(&launch_args.path)
                .to_owned(),
            ipc_tx,
            launch_args.image_order_snapshot,
            startup_tx,
            navigation_snapshot,
        )?;
    }
    if let Some(startup) = startup_rx {
        startup
            .recv_timeout(std::time::Duration::from_secs(30))
            .context("Rebuilt Viewer startup could not be confirmed")??;
    }
    Ok(())
}
