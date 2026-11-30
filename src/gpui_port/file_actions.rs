//! GPUI adapter for the Original's Windows file-management semantics.
//! No batch rename/delete happens until the user explicitly confirms the action.
//! The disk operation and associated persistent book/group/favorite state
//! are coordinated here to avoid orphaning metadata.

use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::sync::{OnceLock, mpsc};

use anyhow::{Context as _, Result, bail};
use tokio::sync::oneshot;

#[cfg(windows)]
struct ShellActionRequest {
    action: ShellAction,
    path: PathBuf,
    result_tx: oneshot::Sender<Result<()>>,
}

#[cfg(windows)]
fn shell_action_sender() -> Result<&'static mpsc::Sender<ShellActionRequest>> {
    static SHELL_ACTION_SENDER: OnceLock<
        std::result::Result<mpsc::Sender<ShellActionRequest>, String>,
    > = OnceLock::new();
    SHELL_ACTION_SENDER
        .get_or_init(|| {
            let (sender, receiver) = mpsc::channel::<ShellActionRequest>();
            match std::thread::Builder::new()
                .name("cbz-shell-actions".to_owned())
                .spawn(move || {
                    while let Ok(request) = receiver.recv() {
                        let result = run_shell_action_on_sta(request.action, &request.path);
                        let _ = request.result_tx.send(result);
                    }
                }) {
                Ok(_) => Ok(sender),
                Err(error) => Err(error.to_string()),
            }
        })
        .as_ref()
        .map_err(|error| anyhow::anyhow!("failed to start Windows Shell worker: {error}"))
}

#[derive(Clone, Copy)]
pub(crate) enum ShellAction {
    DefaultApplication,
    Explorer,
}

/// Run ShellExecute away from GPUI's event thread. ShellExecute can dispatch
/// Windows messages while resolving file associations, so calling it while a
/// GPUI entity is mutably borrowed can re-enter the window procedure.
pub(crate) fn spawn_shell_action(
    action: ShellAction,
    path: PathBuf,
) -> Result<oneshot::Receiver<Result<()>>> {
    let (result_tx, result_rx) = oneshot::channel();
    #[cfg(windows)]
    shell_action_sender()?
        .send(ShellActionRequest {
            action,
            path,
            result_tx,
        })
        .map_err(|_| anyhow::anyhow!("Windows Shell worker stopped"))?;
    #[cfg(not(windows))]
    std::thread::Builder::new()
        .name("cbz-shell-action".to_owned())
        .spawn(move || {
            let result = match action {
                ShellAction::DefaultApplication => open_with_default_app(&path),
                ShellAction::Explorer => open_in_explorer(&path),
            };

            let _ = result_tx.send(result);
        })
        .context("failed to start Windows Shell thread")?;
    Ok(result_rx)
}

#[cfg(windows)]
fn run_shell_action_on_sta(action: ShellAction, path: &Path) -> Result<()> {
    use windows::Win32::{
        Foundation::{LPARAM, WPARAM},
        System::Threading::GetCurrentThreadId,
        UI::WindowsAndMessaging::{
            DispatchMessageW, GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostQuitMessage,
            PostThreadMessageW, TranslateMessage,
        },
    };

    const SHELL_ACTION_MESSAGE: u32 = 0x8001;

    let _com =
        crate::platform::com::ComApartment::new().context("initialize COM for Windows Shell")?;
    let thread_id = unsafe { GetCurrentThreadId() };
    let mut message = MSG::default();

    // Give this STA its own pump and queue its one Shell action. Any nested
    // Shell/COM dispatch stays on this thread, away from GPUI's AppCell.
    let _ = unsafe { PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE) };
    unsafe { PostThreadMessageW(thread_id, SHELL_ACTION_MESSAGE, WPARAM(0), LPARAM(0)) }
        .context("queue Windows Shell action")?;

    let mut result = None;
    loop {
        let received = unsafe { GetMessageW(&mut message, None, 0, 0) };
        if received.0 == -1 {
            return Err(std::io::Error::last_os_error()).context("Windows Shell message loop");
        }
        if received.0 == 0 {
            break;
        }

        if message.message == SHELL_ACTION_MESSAGE {
            result = Some(match action {
                ShellAction::DefaultApplication => {
                    let result_code = crate::infra::fs::open_with_default_app(path);
                    if result_code > 32 {
                        tracing::debug!(path = %path.display(), "video OS open success");
                    } else {
                        tracing::debug!(path = %path.display(), "video OS open failure");
                    }
                    Ok(())
                }
                ShellAction::Explorer => {
                    let _ = crate::infra::fs::open_with_shell_execute(path);
                    Ok(())
                }
            });
            unsafe { PostQuitMessage(0) };
        } else {
            unsafe {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }

    result.unwrap_or_else(|| bail!("Windows Shell thread exited before running its action"))
}

#[cfg(windows)]
pub fn copy_to_clipboard(paths: &[PathBuf]) -> Result<()> {
    if paths.is_empty() {
        return Ok(());
    }
    crate::infra::fs::copy_files_to_clipboard(paths).map_err(anyhow::Error::msg)
}

#[cfg(not(windows))]
pub fn copy_to_clipboard(_: &[PathBuf]) -> Result<()> {
    bail!("file clipboard supported on Windows only")
}

#[cfg(not(windows))]
fn open_in_explorer(_: &Path) -> Result<()> {
    bail!("Explorer requires Windows")
}

#[cfg(not(windows))]
fn open_with_default_app(_: &Path) -> Result<()> {
    bail!("Windows default application unavailable")
}
