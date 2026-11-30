#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
// GPUI port uses the *identical* archive, cache, preferences and worker modules
// shipped in the Original Public source. Only UI modules are replaced.
#![allow(dead_code)]

mod app_identity;
mod domain;
mod gpui_port;
mod infra;
mod launch;
mod platform;
mod process_logging;
mod repaint;
mod session;
mod util;

use launch::parse_launch_options;

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    process_logging::initialize(&args);
    if args.get(1).is_some_and(|arg| arg == "--settings") && args.len() == 2 {
        gpui_port::settings_window::run();
        return Ok(());
    }

    match parse_launch_options(args) {
        Ok(launch) => {
            tracing::debug!(
                mode = ?launch.mode,
                initial_library_dir = ?launch.initial_library_dir,
                startup_select_path = ?launch.startup_select_path,
                has_pipe = launch.pipe_name.is_some(),
                viewer_snapshot_only_ipc = launch.viewer_snapshot_only_ipc,
                viewer_start_page = ?launch.viewer_start_page,
                viewer_offline = launch.viewer_offline,
                start_fullscreen = launch.start_fullscreen,
                viewer_window_pos = ?launch.viewer_window_pos,
                viewer_monitor_rect = ?launch.viewer_monitor_rect,
                viewer_fullscreen_target = ?launch.viewer_fullscreen_target,
                "startup launch options parsed"
            );
            gpui_port::window::run(launch)?;
            Ok(())
        }
        Err(error) => {
            eprintln!("Error: {error}");
            tracing::error!(error = %error, "startup argument parse failed");
            Err(error)
        }
    }
}
