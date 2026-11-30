use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{collections::HashSet, sync::Mutex, sync::OnceLock};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Dwm::{DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DwmSetWindowAttribute},
    Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow},
    UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
    UI::WindowsAndMessaging::{
        AdjustWindowRectEx, CS_DBLCLKS, DefWindowProcW, GCL_STYLE, GWL_EXSTYLE, GWL_STYLE,
        GetClassLongPtrW, GetForegroundWindow, GetWindowLongPtrW, GetWindowPlacement,
        GetWindowRect, IsZoomed, SC_KEYMENU, SW_SHOWMAXIMIZED, SetClassLongPtrW, WINDOW_EX_STYLE,
        WINDOW_STYLE, WINDOWPLACEMENT, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_NCDESTROY,
        WM_SYSCOMMAND, WM_SYSKEYDOWN, WM_SYSKEYUP,
    },
};

const CAPTION_KEYBOARD_MENU_SUBCLASS_ID: usize = 0x4342_5a49;

fn client_double_click_windows() -> &'static Mutex<HashSet<isize>> {
    static WINDOWS: OnceLock<Mutex<HashSet<isize>>> = OnceLock::new();
    WINDOWS.get_or_init(|| Mutex::new(HashSet::new()))
}

pub(crate) enum StartupRestoreRectAdjustment {
    Retry,
    Applied,
}

pub(crate) enum FullscreenWindowedRectAdjustment {
    Retry,
    Applied,
    Invalid,
}

pub(crate) fn is_foreground_window(window: &gpui_kit::Window) -> bool {
    foreground_window_matches(main_window_hwnd(window), unsafe { GetForegroundWindow() })
}

pub(crate) fn outer_window_rect(window: &gpui_kit::Window) -> Option<[f32; 4]> {
    let hwnd = main_window_hwnd(window)?;
    let mut rect = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rect).ok()? };
    let scale = window.scale_factor();
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    Some([
        rect.left as f32 / scale,
        rect.top as f32 / scale,
        (rect.right - rect.left) as f32 / scale,
        (rect.bottom - rect.top) as f32 / scale,
    ])
}

pub(crate) fn set_outer_window_position(
    window: &gpui_kit::Window,
    position: [f32; 2],
) -> StartupRestoreRectAdjustment {
    let Some(hwnd) = main_window_hwnd(window) else {
        return StartupRestoreRectAdjustment::Retry;
    };
    if !position.iter().all(|value| value.is_finite()) {
        return StartupRestoreRectAdjustment::Applied;
    }
    let scale = window.scale_factor();
    if !scale.is_finite() || scale <= 0.0 {
        return StartupRestoreRectAdjustment::Retry;
    }
    let x = (position[0] * scale).round() as i32;
    let y = (position[1] * scale).round() as i32;
    let mut current_rect = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut current_rect) }.is_ok()
        && current_rect.left == x
        && current_rect.top == y
    {
        return StartupRestoreRectAdjustment::Applied;
    }
    // Posting confirms only that the UI thread accepted the command. Keep the
    // existing startup retry alive until a later frame observes the position.
    if let Err(error) = crate::platform::windows_dispatch::queue_window_position(hwnd, x, y) {
        tracing::warn!(%error, "failed to queue viewer startup window position");
        StartupRestoreRectAdjustment::Retry
    } else {
        StartupRestoreRectAdjustment::Retry
    }
}

fn outer_rect_pixels(rect: [f32; 4], scale: f32) -> Option<[i32; 4]> {
    if !rect.iter().all(|value| value.is_finite())
        || rect[2] <= 0.0
        || rect[3] <= 0.0
        || !scale.is_finite()
        || scale <= 0.0
    {
        return None;
    }

    let to_pixels = |value: f32| {
        let pixels = (value as f64 * scale as f64).round();
        (pixels >= i32::MIN as f64 && pixels <= i32::MAX as f64).then_some(pixels as i32)
    };
    let [x, y, width, height] = rect.map(to_pixels);
    let [x, y, width, height] = [x?, y?, width?, height?];
    (width > 0 && height > 0).then_some([x, y, width, height])
}

pub(crate) fn set_outer_window_rect(
    window: &gpui_kit::Window,
    rect: [f32; 4],
) -> StartupRestoreRectAdjustment {
    let Some(hwnd) = main_window_hwnd(window) else {
        return StartupRestoreRectAdjustment::Retry;
    };
    let Some([x, y, width, height]) = outer_rect_pixels(rect, window.scale_factor()) else {
        tracing::warn!("ignored invalid saved Library outer window rectangle");
        return StartupRestoreRectAdjustment::Applied;
    };
    if window.is_maximized() || window.is_fullscreen() {
        return StartupRestoreRectAdjustment::Retry;
    }

    let mut current_rect = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut current_rect) }.is_ok()
        && current_rect.left == x
        && current_rect.top == y
        && current_rect.right - current_rect.left == width
        && current_rect.bottom - current_rect.top == height
    {
        return StartupRestoreRectAdjustment::Applied;
    }

    if let Err(error) =
        crate::platform::windows_dispatch::queue_window_rect(hwnd, x, y, width, height)
    {
        tracing::warn!(%error, "failed to queue Library startup outer window rectangle");
    }
    StartupRestoreRectAdjustment::Retry
}

pub(crate) fn apply_outer_window_rect_once(
    window: &gpui_kit::Window,
    rect: [f32; 4],
) -> FullscreenWindowedRectAdjustment {
    let Some(hwnd) = main_window_hwnd(window) else {
        return FullscreenWindowedRectAdjustment::Retry;
    };
    // Viewer geometry stores an outer-origin position with client-area size.
    let [_, _, client_width, client_height] = rect;
    if !rect.iter().all(|value| value.is_finite()) || client_width <= 0. || client_height <= 0. {
        tracing::warn!("ignored invalid saved Viewer window rectangle");
        return FullscreenWindowedRectAdjustment::Invalid;
    }
    let scale = window.scale_factor();
    if !scale.is_finite() || scale <= 0. {
        return FullscreenWindowedRectAdjustment::Retry;
    }
    if window.is_maximized() || window.is_fullscreen() {
        return FullscreenWindowedRectAdjustment::Retry;
    }
    let Some([x, y, client_width, client_height]) = outer_rect_pixels(rect, scale) else {
        tracing::warn!("could not convert saved Viewer client rectangle to pixels");
        return FullscreenWindowedRectAdjustment::Invalid;
    };
    // Use the same Win32 client-to-outer conversion as maximized restoration.
    let Some((width, height)) = client_size_to_outer_size(hwnd, client_width, client_height) else {
        tracing::warn!("could not convert saved Viewer client size to outer window size");
        return FullscreenWindowedRectAdjustment::Invalid;
    };

    let mut current_rect = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut current_rect) }.is_ok()
        && current_rect.left == x
        && current_rect.top == y
        && current_rect.right - current_rect.left == width
        && current_rect.bottom - current_rect.top == height
    {
        return FullscreenWindowedRectAdjustment::Applied;
    }

    if let Err(error) =
        crate::platform::windows_dispatch::queue_window_rect(hwnd, x, y, width, height)
    {
        tracing::warn!(%error, "failed to queue saved Viewer window rectangle");
    }
    // Queueing only schedules SetWindowPos. Completion is reported on a later
    // render after GetWindowRect observes the requested outer rectangle.
    FullscreenWindowedRectAdjustment::Retry
}

pub(crate) fn adjust_maximized_viewer_restore_rect(
    window: &gpui_kit::Window,
    saved_rect: [f32; 4],
) -> StartupRestoreRectAdjustment {
    let Some(hwnd) = main_window_hwnd(window) else {
        return StartupRestoreRectAdjustment::Retry;
    };
    let mut placement = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    let placement_ready = unsafe { GetWindowPlacement(hwnd, &mut placement).is_ok() };
    let show_maximized = placement.showCmd == SW_SHOWMAXIMIZED.0 as u32;
    if !(window.is_maximized()
        && placement_ready
        && unsafe { IsZoomed(hwnd).as_bool() }
        && show_maximized)
    {
        return StartupRestoreRectAdjustment::Retry;
    }

    let current_rect = placement.rcNormalPosition;
    let Some(placement) = startup_restore_rect_placement(hwnd, placement, saved_rect) else {
        return StartupRestoreRectAdjustment::Retry;
    };
    let target_rect = placement.rcNormalPosition;
    if current_rect.left == target_rect.left
        && current_rect.top == target_rect.top
        && current_rect.right == target_rect.right
        && current_rect.bottom == target_rect.bottom
    {
        return StartupRestoreRectAdjustment::Applied;
    }
    // The queued command has not yet changed WINDOWPLACEMENT; the next frame
    // will verify the OS-reported restore rectangle before ending retries.
    if let Err(error) = crate::platform::windows_dispatch::queue_window_placement(hwnd, placement) {
        tracing::warn!(%error, "failed to queue viewer startup restore rectangle");
        StartupRestoreRectAdjustment::Retry
    } else {
        StartupRestoreRectAdjustment::Retry
    }
}

fn main_window_hwnd(window: &gpui_kit::Window) -> Option<HWND> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(handle) => Some(HWND(handle.hwnd.get() as *mut core::ffi::c_void)),
        _ => None,
    }
}

/// The Windows GPUI backend creates borderless app windows even when the
/// titlebar is configured as opaque. Defer restoring the native caption until
/// the launch App borrow has ended because the Win32 frame change can request
/// a frame synchronously from the window procedure.
pub(crate) fn restore_native_titlebar(window: &gpui_kit::Window) {
    let Some(hwnd) = main_window_hwnd(window) else {
        return;
    };
    if let Err(error) = crate::platform::windows_dispatch::queue_native_titlebar_restore(hwnd) {
        tracing::warn!(%error, "failed to queue native Windows titlebar restoration");
    }
}

pub(crate) fn sync_native_titlebar_theme(
    window: &gpui_kit::Window,
    background: gpui_kit::Hsla,
    foreground: gpui_kit::Hsla,
    last_colors: &mut Option<(u32, u32)>,
) {
    let colors = (hsla_to_colorref(background), hsla_to_colorref(foreground));
    if *last_colors == Some(colors) {
        return;
    }
    let Some(hwnd) = main_window_hwnd(window) else {
        return;
    };

    let (caption_color, text_color) = colors;
    let caption_result = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_COLOR,
            (&caption_color as *const u32).cast(),
            std::mem::size_of_val(&caption_color) as u32,
        )
    };
    let text_result = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_TEXT_COLOR,
            (&text_color as *const u32).cast(),
            std::mem::size_of_val(&text_color) as u32,
        )
    };
    *last_colors = Some(colors);
    if let Err(error) = caption_result {
        tracing::debug!(%error, "Windows does not accept a custom native titlebar color");
    }
    if let Err(error) = text_result {
        tracing::debug!(%error, "Windows does not accept a custom native titlebar text color");
    }
}

fn hsla_to_colorref(color: gpui_kit::Hsla) -> u32 {
    let rgb = color.to_rgb();
    let red = (rgb.r.clamp(0.0, 1.0) * 255.0).round() as u32;
    let green = (rgb.g.clamp(0.0, 1.0) * 255.0).round() as u32;
    let blue = (rgb.b.clamp(0.0, 1.0) * 255.0).round() as u32;
    red | (green << 8) | (blue << 16)
}

/// Installs the caption handler and controls the client-message compatibility shim.
/// The GPUI Kit Windows backend dispatches `WM_LBUTTONDOWN`; normal app windows
/// translate the corresponding double-click message while modal barriers pause it.
pub(crate) fn install_caption_keyboard_menu_handler(
    window: &gpui_kit::Window,
    translate_client_double_click: bool,
) {
    let Some(hwnd) = main_window_hwnd(window) else {
        return;
    };
    if let Ok(mut windows) = client_double_click_windows().lock() {
        if translate_client_double_click {
            windows.insert(hwnd.0 as isize);
        } else {
            windows.remove(&(hwnd.0 as isize));
        }
    }
    unsafe {
        enable_caption_double_click(hwnd);
        if !SetWindowSubclass(
            hwnd,
            Some(caption_keyboard_menu_subclass),
            CAPTION_KEYBOARD_MENU_SUBCLASS_ID,
            0,
        )
        .as_bool()
        {
            tracing::warn!("failed to install the caption keyboard system-menu handler");
        }
    }
}

unsafe extern "system" fn caption_keyboard_menu_subclass(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _subclass_id: usize,
    _reference_data: usize,
) -> LRESULT {
    if message == WM_LBUTTONDBLCLK {
        let translate = client_double_click_windows()
            .lock()
            .map(|windows| windows.contains(&(hwnd.0 as isize)))
            .unwrap_or(false);
        if translate {
            return unsafe { DefSubclassProc(hwnd, WM_LBUTTONDOWN, wparam, lparam) };
        }
    }
    if (message == WM_SYSKEYDOWN || message == WM_SYSKEYUP) && wparam.0 == 0x20 {
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    }
    if message == WM_SYSCOMMAND && (wparam.0 as u32 & 0xfff0) == SC_KEYMENU {
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    }

    let result = unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
    if message == WM_NCDESTROY {
        if let Ok(mut windows) = client_double_click_windows().lock() {
            windows.remove(&(hwnd.0 as isize));
        }
        unsafe {
            let _ = RemoveWindowSubclass(
                hwnd,
                Some(caption_keyboard_menu_subclass),
                CAPTION_KEYBOARD_MENU_SUBCLASS_ID,
            );
        }
    }
    result
}

unsafe fn enable_caption_double_click(hwnd: HWND) {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    let enabled = *ENABLED.get_or_init(|| {
        let current = unsafe { GetClassLongPtrW(hwnd, GCL_STYLE) };
        if current == 0 {
            tracing::warn!("failed to read the GPUI window class style");
            return false;
        }
        let double_clicks = CS_DBLCLKS.0 as usize;
        if current & double_clicks != 0 {
            return true;
        }
        let previous =
            unsafe { SetClassLongPtrW(hwnd, GCL_STYLE, (current | double_clicks) as isize) };
        if previous == 0 {
            tracing::warn!("failed to enable non-client double-click messages");
            false
        } else {
            true
        }
    });
    if !enabled {
        tracing::warn!("caption double-click messages may not be available");
    }
}

fn foreground_window_matches(window_hwnd: Option<HWND>, foreground_hwnd: HWND) -> bool {
    window_hwnd
        .is_some_and(|window_hwnd| !window_hwnd.0.is_null() && window_hwnd == foreground_hwnd)
}

fn startup_restore_rect_placement(
    hwnd: HWND,
    mut placement: WINDOWPLACEMENT,
    [x, y, w, h]: [f32; 4],
) -> Option<WINDOWPLACEMENT> {
    let inner_w = w.round().max(1.0) as i32;
    let inner_h = h.round().max(1.0) as i32;
    let (outer_w, outer_h) = client_size_to_outer_size(hwnd, inner_w, inner_h)?;

    let mut work_offset_x = 0;
    let mut work_offset_y = 0;
    unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if !monitor.0.is_null() {
            let mut monitor_info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(monitor, &mut monitor_info).as_bool() {
                work_offset_x = monitor_info.rcWork.left - monitor_info.rcMonitor.left;
                work_offset_y = monitor_info.rcWork.top - monitor_info.rcMonitor.top;
            }
        }
    }
    let left = x.round() as i32 - work_offset_x;
    let top = y.round() as i32 - work_offset_y;
    placement.rcNormalPosition.left = left;
    placement.rcNormalPosition.top = top;
    placement.rcNormalPosition.right = left + outer_w;
    placement.rcNormalPosition.bottom = top + outer_h;
    Some(placement)
}

fn client_size_to_outer_size(
    hwnd: HWND,
    client_width: i32,
    client_height: i32,
) -> Option<(i32, i32)> {
    if client_width <= 0 || client_height <= 0 {
        return None;
    }
    let style = WINDOW_STYLE(unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32);
    let exstyle = WINDOW_EX_STYLE(unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32);
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: client_width,
        bottom: client_height,
    };
    if unsafe { AdjustWindowRectEx(&mut rect, style, false, exstyle) }.is_err() {
        return None;
    }
    let outer_width = rect.right - rect.left;
    let outer_height = rect.bottom - rect.top;
    (outer_width > 0 && outer_height > 0).then_some((outer_width, outer_height))
}
