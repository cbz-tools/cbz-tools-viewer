use std::borrow::Borrow;

pub(crate) fn close_window<C>(window: &mut gpui_kit::Window, cx: &mut C)
where
    C: Borrow<gpui_kit::App>,
{
    #[cfg(windows)]
    {
        let app = <C as Borrow<gpui_kit::App>>::borrow(cx);
        if app.windows().len() == 1 {
            crate::process_logging::begin_final_window_teardown();
        }
        if let Err(error) = windows_dispatch::queue_window_close(window, app.to_async()) {
            tracing::warn!(%error, "failed to defer GPUI window removal until after native hide");
            window.remove_window();
        }
    }

    #[cfg(not(windows))]
    window.remove_window();
}

#[cfg(windows)]
pub(crate) mod com;
#[cfg(all(windows, feature = "gpui-ui"))]
pub(crate) mod windows_dispatch;
#[cfg(all(windows, feature = "gpui-ui"))]
pub(crate) mod windows_drag;
#[cfg(windows)]
pub(crate) mod windows_monitor;
#[cfg(all(windows, feature = "gpui-ui"))]
pub(crate) mod windows_window;
