use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    path::PathBuf,
};

use anyhow::{Context as _, Result, anyhow, bail};
use gpui_kit::AppContext as _;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        Graphics::Gdi::ScreenToClient,
        System::Threading::GetCurrentThreadId,
        UI::{
            Input::KeyboardAndMouse::{GetAsyncKeyState, SetCapture, VK_F4, VK_LBUTTON},
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::{
                GWL_STYLE, GetCursorPos, GetWindowLongPtrW, GetWindowThreadProcessId, IsWindow,
                IsWindowVisible, PostMessageW, SC_CLOSE, SPI_GETWORKAREA, SW_HIDE,
                SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
                SetWindowLongPtrW, SetWindowPlacement, SetWindowPos, ShowWindow, WINDOWPLACEMENT,
                WM_APP, WM_CHAR, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP,
                WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL,
                WM_NCDESTROY, WM_NCLBUTTONDOWN, WM_NCLBUTTONUP, WM_NCMBUTTONDOWN, WM_NCMBUTTONUP,
                WM_NCMOUSELEAVE, WM_NCMOUSEMOVE, WM_NCRBUTTONDOWN, WM_NCRBUTTONUP, WM_RBUTTONDOWN,
                WM_RBUTTONUP, WM_SETTINGCHANGE, WM_SYSCHAR, WM_SYSCOMMAND, WM_SYSKEYDOWN,
                WM_SYSKEYUP, WM_XBUTTONDOWN, WM_XBUTTONUP, WS_CAPTION,
            },
        },
    },
    core::Error as WinError,
};

const NATIVE_COMMAND_MESSAGE: u32 = WM_APP + 0x3a1;
const NATIVE_COMMAND_SUBCLASS_ID: usize = 0x4342_5a4e;

#[derive(Default)]
struct NativeWindowQueue {
    commands: VecDeque<NativeCommand>,
    message_posted: bool,
    suppress_pointer_until_release: bool,
    close_after_drag: bool,
    close_retry_count: u8,
    close_requested: bool,
}

#[derive(Default)]
struct NativeDispatchState {
    windows: HashMap<isize, NativeWindowQueue>,
    external_drag_active: bool,
}

enum NativeCommand {
    CloseWindow {
        app: gpui_kit::AsyncApp,
        window: gpui_kit::AnyWindowHandle,
    },
    FileDrag(Vec<PathBuf>),
    WindowPosition {
        x: i32,
        y: i32,
    },
    WindowRect {
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    },
    WindowPlacement(WINDOWPLACEMENT),
    RestoreNativeTitlebar,
}

thread_local! {
    static NATIVE_DISPATCH: RefCell<NativeDispatchState> = RefCell::new(NativeDispatchState::default());
}

pub(crate) fn queue_file_drag(window: &gpui_kit::Window, paths: &[PathBuf]) -> Result<()> {
    if paths.is_empty() {
        bail!("external drag source is empty");
    }
    let hwnd = main_window_hwnd(window)?;
    enqueue(hwnd, NativeCommand::FileDrag(paths.to_vec()))
}

pub(crate) fn queue_window_position(hwnd: HWND, x: i32, y: i32) -> Result<()> {
    enqueue(hwnd, NativeCommand::WindowPosition { x, y })
}

pub(crate) fn queue_window_rect(hwnd: HWND, x: i32, y: i32, width: i32, height: i32) -> Result<()> {
    enqueue(
        hwnd,
        NativeCommand::WindowRect {
            x,
            y,
            width,
            height,
        },
    )
}

pub(crate) fn queue_window_placement(hwnd: HWND, placement: WINDOWPLACEMENT) -> Result<()> {
    enqueue(hwnd, NativeCommand::WindowPlacement(placement))
}

pub(crate) fn queue_native_titlebar_restore(hwnd: HWND) -> Result<()> {
    enqueue(hwnd, NativeCommand::RestoreNativeTitlebar)
}

pub(crate) fn queue_window_close(window: &gpui_kit::Window, app: gpui_kit::AsyncApp) -> Result<()> {
    let hwnd = main_window_hwnd(window)?;
    enqueue(
        hwnd,
        NativeCommand::CloseWindow {
            app,
            window: gpui_kit::Window::window_handle(window),
        },
    )
}

pub(crate) fn external_drag_active() -> bool {
    NATIVE_DISPATCH.with(|state| {
        state
            .try_borrow()
            .map(|state| state.external_drag_active)
            .unwrap_or(true)
    })
}

fn main_window_hwnd(window: &gpui_kit::Window) -> Result<HWND> {
    let handle =
        HasWindowHandle::window_handle(window).map_err(|_| anyhow!("get GPUI window handle"))?;
    match handle.as_raw() {
        RawWindowHandle::Win32(handle) => Ok(HWND(handle.hwnd.get() as *mut core::ffi::c_void)),
        _ => bail!("GPUI window does not expose a Win32 HWND"),
    }
}

fn enqueue(hwnd: HWND, command: NativeCommand) -> Result<()> {
    if hwnd.0.is_null() || !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        bail!("GPUI window is no longer available");
    }
    let current_thread = unsafe { GetCurrentThreadId() };
    let window_thread = unsafe { GetWindowThreadProcessId(hwnd, None) };
    if window_thread == 0 || window_thread != current_thread {
        bail!("native GPUI operation must run on the window's owning thread");
    }

    if !unsafe {
        SetWindowSubclass(
            hwnd,
            Some(native_command_subclass),
            NATIVE_COMMAND_SUBCLASS_ID,
            0,
        )
    }
    .as_bool()
    {
        return Err(WinError::from_thread()).context("install native GPUI message adapter");
    }

    let is_close = matches!(&command, NativeCommand::CloseWindow { .. });
    let (should_post, replaced_pending_command, retry_pending_queue) =
        NATIVE_DISPATCH.with(|state| -> Result<(bool, bool, bool)> {
            let mut state = state
                .try_borrow_mut()
                .map_err(|_| anyhow!("native GPUI message adapter is already active"))?;
            if state.external_drag_active && matches!(&command, NativeCommand::FileDrag(_)) {
                bail!("an external file drag is already active");
            }

            let queue = state.windows.entry(hwnd.0 as isize).or_default();
            if queue.close_requested {
                if queue.message_posted || queue.commands.is_empty() {
                    return Ok((false, false, false));
                }

                // A prior PostMessageW failed after close was queued. Keep the
                // close latch, but let a later enqueue wake the accepted work.
                queue.message_posted = true;
                return Ok((true, false, true));
            }
            if is_close {
                queue.close_requested = true;
            }
            if matches!(&command, NativeCommand::FileDrag(_))
                && queue
                    .commands
                    .iter()
                    .any(|queued| matches!(queued, NativeCommand::FileDrag(_)))
            {
                bail!("an external file drag is already queued");
            }
            let coalesce_start = queue
                .commands
                .iter()
                .rposition(|queued| matches!(queued, NativeCommand::FileDrag(_)));
            let coalesce_start = coalesce_start.map_or(0, |index| index + 1);
            let replace_index = queue
                .commands
                .iter()
                .enumerate()
                .skip(coalesce_start)
                .rev()
                .find_map(|(index, queued)| {
                    same_window_command_kind(queued, &command).then_some(index)
                });
            let replaced_pending_command = if let Some(index) = replace_index {
                queue.commands.remove(index);
                // Append at the latest request's logical position so a queued
                // FileDrag or the other window operation retains its ordering.
                queue.commands.push_back(command);
                true
            } else {
                queue.commands.push_back(command);
                false
            };
            if queue.message_posted {
                Ok((false, replaced_pending_command, false))
            } else {
                queue.message_posted = true;
                Ok((true, replaced_pending_command, false))
            }
        })?;

    if should_post
        && let Err(error) =
            unsafe { PostMessageW(Some(hwnd), NATIVE_COMMAND_MESSAGE, WPARAM(0), LPARAM(0)) }
    {
        NATIVE_DISPATCH.with(|state| {
            if let Ok(mut state) = state.try_borrow_mut()
                && let Some(queue) = state.windows.get_mut(&(hwnd.0 as isize))
            {
                // Remove only a newly appended command. If this call replaced
                // an older pending window request, keep the latest value for
                // a later enqueue to wake the per-window queue again.
                if !retry_pending_queue {
                    if !replaced_pending_command {
                        queue.commands.pop_back();
                    }
                    if is_close {
                        queue.close_requested = false;
                    }
                }
                queue.message_posted = false;
            }
        });
        return Err(error).context("post native GPUI operation");
    }

    Ok(())
}

fn same_window_command_kind(left: &NativeCommand, right: &NativeCommand) -> bool {
    matches!(
        (left, right),
        (
            NativeCommand::WindowPosition { .. },
            NativeCommand::WindowPosition { .. }
        ) | (
            NativeCommand::WindowRect { .. },
            NativeCommand::WindowRect { .. }
        ) | (
            NativeCommand::WindowPlacement(_),
            NativeCommand::WindowPlacement(_)
        ) | (
            NativeCommand::RestoreNativeTitlebar,
            NativeCommand::RestoreNativeTitlebar
        )
    )
}

unsafe extern "system" fn native_command_subclass(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _subclass_id: usize,
    _reference_data: usize,
) -> LRESULT {
    if message == NATIVE_COMMAND_MESSAGE {
        dispatch_one(hwnd);
        post_deferred_close(hwnd);
        return LRESULT(0);
    }

    let external_drag_active = external_drag_active();
    let close_requested = message == windows::Win32::UI::WindowsAndMessaging::WM_CLOSE
        || (message == WM_SYSCOMMAND && (wparam.0 as u32 & 0xfff0) == SC_CLOSE)
        || (message == WM_SYSKEYDOWN && wparam.0 == VK_F4.0 as usize);
    if external_drag_active && close_requested {
        NATIVE_DISPATCH.with(|state| {
            if let Ok(mut state) = state.try_borrow_mut()
                && let Some(queue) = state.windows.get_mut(&(hwnd.0 as isize))
            {
                queue.close_after_drag = true;
            }
        });
        return LRESULT(0);
    }

    if external_drag_active && message == WM_LBUTTONUP {
        // OLE owns the release while SHDoDragDrop is active. GPUI receives a
        // matching release after the OLE loop returns.
        return LRESULT(0);
    }

    if external_drag_active && is_drag_owned_input(message) {
        return LRESULT(0);
    }

    let suppress_pointer = NATIVE_DISPATCH.with(|state| {
        state
            .try_borrow()
            .ok()
            .and_then(|state| {
                state
                    .windows
                    .get(&(hwnd.0 as isize))
                    .map(|queue| queue.suppress_pointer_until_release)
            })
            .unwrap_or(false)
    });
    if suppress_pointer && is_pointer_input(message) {
        let left_button_released = unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } >= 0;
        if message == WM_LBUTTONUP && left_button_released {
            NATIVE_DISPATCH.with(|state| {
                if let Ok(mut state) = state.try_borrow_mut()
                    && let Some(queue) = state.windows.get_mut(&(hwnd.0 as isize))
                {
                    queue.suppress_pointer_until_release = false;
                }
            });
            // Let GPUI release its logical drag and pointer capture.
        } else if left_button_released {
            NATIVE_DISPATCH.with(|state| {
                if let Ok(mut state) = state.try_borrow_mut()
                    && let Some(queue) = state.windows.get_mut(&(hwnd.0 as isize))
                {
                    queue.suppress_pointer_until_release = false;
                }
            });
            post_mouse_release(hwnd);
            return LRESULT(0);
        } else {
            return LRESULT(0);
        }
    }

    let result = unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
    if message == WM_NCDESTROY {
        NATIVE_DISPATCH.with(|state| {
            if let Ok(mut state) = state.try_borrow_mut() {
                state.windows.remove(&(hwnd.0 as isize));
            }
        });
        unsafe {
            let _ = RemoveWindowSubclass(
                hwnd,
                Some(native_command_subclass),
                NATIVE_COMMAND_SUBCLASS_ID,
            );
        }
    }
    result
}

fn dispatch_one(hwnd: HWND) {
    let command = NATIVE_DISPATCH.with(|state| {
        let Ok(mut state) = state.try_borrow_mut() else {
            return None;
        };
        let drag_active = state.external_drag_active;
        let command = {
            let queue = state.windows.get_mut(&(hwnd.0 as isize))?;
            queue.message_posted = false;
            if drag_active {
                None
            } else {
                queue.commands.pop_front()
            }
        };
        if matches!(&command, Some(NativeCommand::FileDrag(_))) {
            state.external_drag_active = true;
        }
        command
    });

    let Some(command) = command else {
        schedule_pending_messages();
        return;
    };

    let file_drag = matches!(&command, NativeCommand::FileDrag(_));
    let mut drag_started = false;
    match command {
        NativeCommand::FileDrag(paths) => {
            if unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } >= 0 {
                tracing::debug!(
                    count = paths.len(),
                    "external drag cancelled before OLE start"
                );
            } else {
                drag_started = true;
                if let Err(error) =
                    crate::platform::windows_drag::start_file_drag(hwnd.0 as isize, &paths)
                {
                    tracing::error!(
                        count = paths.len(),
                        first = %paths.first().map_or_else(String::new, |path| path.display().to_string()),
                        error = %error,
                        "external drag failed"
                    );
                }
            }
        }
        NativeCommand::CloseWindow { app, window } => {
            let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
            let hidden = !unsafe { IsWindowVisible(hwnd) }.as_bool();
            if hidden {
                tracing::debug!("verified GPUI window hidden before logical removal");
            } else {
                tracing::warn!("GPUI window remained visible after synchronous hide request");
            }

            app.spawn(async move |cx| {
                if let Err(error) = cx.update_window(window, |_, window, _| window.remove_window())
                {
                    tracing::warn!(%error, "failed to remove GPUI window after native hide");
                }
            })
            .detach();
        }
        NativeCommand::WindowPosition { x, y } => {
            if let Err(error) = unsafe {
                SetWindowPos(
                    hwnd,
                    None,
                    x,
                    y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                )
            } {
                tracing::warn!(%error, "failed to apply queued GPUI window position");
            }
        }
        NativeCommand::WindowRect {
            x,
            y,
            width,
            height,
        } => {
            if let Err(error) = unsafe {
                SetWindowPos(
                    hwnd,
                    None,
                    x,
                    y,
                    width,
                    height,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                )
            } {
                tracing::warn!(%error, "failed to apply queued GPUI window rectangle");
            }
        }
        NativeCommand::WindowPlacement(placement) => {
            if let Err(error) = unsafe { SetWindowPlacement(hwnd, &placement) } {
                tracing::warn!(%error, "failed to apply queued GPUI window placement");
            }
        }
        NativeCommand::RestoreNativeTitlebar => restore_native_titlebar(hwnd),
    }

    if file_drag {
        NATIVE_DISPATCH.with(|state| {
            if let Ok(mut state) = state.try_borrow_mut() {
                state.external_drag_active = false;
                if let Some(queue) = state.windows.get_mut(&(hwnd.0 as isize))
                    && drag_started
                    && unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } < 0
                {
                    queue.suppress_pointer_until_release = true;
                }
            }
        });
        if drag_started {
            finish_external_drag(hwnd);
        }
        post_deferred_close(hwnd);
    }
    schedule_pending_messages();
}

fn restore_native_titlebar(hwnd: HWND) {
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return;
    }
    let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) };
    if style == 0 {
        tracing::warn!("failed to read the Windows window style for native titlebar restoration");
        return;
    }
    let native_style = style | WS_CAPTION.0 as isize;
    if native_style == style {
        return;
    }
    if unsafe { SetWindowLongPtrW(hwnd, GWL_STYLE, native_style) } == 0 {
        tracing::warn!("failed to restore the native Windows titlebar style");
        return;
    }
    if let Err(error) = unsafe {
        SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
        )
    } {
        tracing::warn!(%error, "failed to refresh the native Windows titlebar frame");
        return;
    }

    // GPUI caches the client/frame offset when it creates the HWND. Refresh
    // that metric after the caption style changes, outside the launch App borrow.
    if let Err(error) = unsafe {
        PostMessageW(
            Some(hwnd),
            WM_SETTINGCHANGE,
            WPARAM(SPI_GETWORKAREA.0 as usize),
            LPARAM(0),
        )
    } {
        tracing::warn!(%error, "failed to queue native titlebar frame metrics refresh");
    }
}

fn is_drag_owned_input(message: u32) -> bool {
    matches!(
        message,
        WM_MOUSEMOVE
            | WM_NCMOUSEMOVE
            | WM_NCMOUSELEAVE
            | WM_LBUTTONDOWN
            | WM_RBUTTONDOWN
            | WM_MBUTTONDOWN
            | WM_XBUTTONDOWN
            | WM_RBUTTONUP
            | WM_MBUTTONUP
            | WM_XBUTTONUP
            | WM_NCLBUTTONDOWN
            | WM_NCRBUTTONDOWN
            | WM_NCMBUTTONDOWN
            | WM_NCLBUTTONUP
            | WM_NCRBUTTONUP
            | WM_NCMBUTTONUP
            | WM_MOUSEWHEEL
            | WM_MOUSEHWHEEL
            | WM_KEYDOWN
            | WM_KEYUP
            | WM_SYSKEYDOWN
            | WM_SYSKEYUP
            | WM_CHAR
            | WM_SYSCHAR
    )
}

fn is_pointer_input(message: u32) -> bool {
    matches!(
        message,
        WM_MOUSEMOVE
            | WM_NCMOUSEMOVE
            | WM_NCMOUSELEAVE
            | WM_LBUTTONDOWN
            | WM_LBUTTONUP
            | WM_RBUTTONDOWN
            | WM_RBUTTONUP
            | WM_MBUTTONDOWN
            | WM_MBUTTONUP
            | WM_XBUTTONDOWN
            | WM_XBUTTONUP
            | WM_NCLBUTTONDOWN
            | WM_NCLBUTTONUP
            | WM_NCRBUTTONDOWN
            | WM_NCRBUTTONUP
            | WM_NCMBUTTONDOWN
            | WM_NCMBUTTONUP
            | WM_MOUSEWHEEL
            | WM_MOUSEHWHEEL
    )
}

fn finish_external_drag(hwnd: HWND) {
    let left_button_down = unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } < 0;
    if left_button_down {
        unsafe { SetCapture(hwnd) };
    } else {
        // OLE may consume the physical release in its modal loop. Deliver one
        // release to GPUI so its internal drag and pointer-capture state reset.
        post_mouse_release(hwnd);
    }
}

fn post_mouse_release(hwnd: HWND) {
    let mut point = windows::Win32::Foundation::POINT::default();
    let lparam = if unsafe { GetCursorPos(&mut point) }.is_ok()
        && unsafe { ScreenToClient(hwnd, &mut point) }.as_bool()
    {
        let packed = (point.x as u16 as u32) | ((point.y as u16 as u32) << 16);
        LPARAM(packed as isize)
    } else {
        LPARAM(0)
    };
    if let Err(error) = unsafe { PostMessageW(Some(hwnd), WM_LBUTTONUP, WPARAM(0), lparam) } {
        tracing::warn!(%error, "failed to release GPUI drag after native OLE drag");
    }
}

fn post_deferred_close(hwnd: HWND) {
    if external_drag_active() {
        return;
    }
    let close_requested = NATIVE_DISPATCH.with(|state| {
        let Ok(state) = state.try_borrow() else {
            return false;
        };
        state
            .windows
            .get(&(hwnd.0 as isize))
            .is_some_and(|queue| queue.close_after_drag)
    });
    if !close_requested {
        return;
    }
    match unsafe {
        PostMessageW(
            Some(hwnd),
            windows::Win32::UI::WindowsAndMessaging::WM_CLOSE,
            WPARAM(0),
            LPARAM(0),
        )
    } {
        Ok(()) => NATIVE_DISPATCH.with(|state| {
            if let Ok(mut state) = state.try_borrow_mut()
                && let Some(queue) = state.windows.get_mut(&(hwnd.0 as isize))
            {
                queue.close_after_drag = false;
                queue.close_retry_count = 0;
            }
        }),
        Err(error) => {
            tracing::warn!(%error, "failed to resume deferred window close after external drag");
            let retry = NATIVE_DISPATCH.with(|state| {
                let Ok(mut state) = state.try_borrow_mut() else {
                    return false;
                };
                state
                    .windows
                    .get_mut(&(hwnd.0 as isize))
                    .is_some_and(|queue| {
                        queue.close_retry_count = queue.close_retry_count.saturating_add(1);
                        queue.close_retry_count <= 5
                    })
            });
            if retry {
                let hwnd_value = hwnd.0 as isize;
                let _ = std::thread::Builder::new()
                    .name("gpui-deferred-close-retry".into())
                    .spawn(move || {
                        std::thread::sleep(std::time::Duration::from_millis(50));
                        let hwnd = HWND(hwnd_value as *mut core::ffi::c_void);
                        if unsafe { IsWindow(Some(hwnd)) }.as_bool()
                            && let Err(error) = unsafe {
                                PostMessageW(
                                    Some(hwnd),
                                    NATIVE_COMMAND_MESSAGE,
                                    WPARAM(0),
                                    LPARAM(0),
                                )
                            }
                        {
                            tracing::warn!(%error, "failed to schedule deferred close retry");
                        }
                    });
            }
        }
    }
}

fn schedule_pending_messages() {
    let targets = NATIVE_DISPATCH.with(|state| {
        let Ok(mut state) = state.try_borrow_mut() else {
            return Vec::new();
        };
        if state.external_drag_active {
            return Vec::new();
        }

        state
            .windows
            .iter_mut()
            .filter_map(|(window, queue)| {
                if queue.commands.is_empty() || queue.message_posted {
                    return None;
                }
                queue.message_posted = true;
                Some(HWND(*window as *mut core::ffi::c_void))
            })
            .collect::<Vec<_>>()
    });

    for hwnd in targets {
        if let Err(error) =
            unsafe { PostMessageW(Some(hwnd), NATIVE_COMMAND_MESSAGE, WPARAM(0), LPARAM(0)) }
        {
            NATIVE_DISPATCH.with(|state| {
                if let Ok(mut state) = state.try_borrow_mut()
                    && let Some(queue) = state.windows.get_mut(&(hwnd.0 as isize))
                {
                    // Keep earlier requests for a later enqueue to retry the
                    // queue post without losing independent window work.
                    queue.message_posted = false;
                }
            });
            tracing::error!(%error, "failed to schedule queued GPUI window operation");
        }
    }
}
