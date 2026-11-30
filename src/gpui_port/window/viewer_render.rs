use super::render_canvas::ViewerCanvasRootInput;
use super::*;

const FULLSCREEN_WINDOWED_RECT_MAX_ATTEMPTS: u8 = 10;

impl Render for ViewerWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (fullscreen, top_hover_end, viewport_height, overlay_visible) =
            self.prepare_window_render_state(window, cx);
        let prepared_pages = self.prepare_viewer_pages();
        let retained_book_display = prepared_pages.retained_book_display;
        let retained_snapshot = if retained_book_display {
            self.retained_book_display.as_ref()
        } else {
            self.last_display_snapshot.as_ref()
        };
        let display_path = retained_snapshot
            .map(|snapshot| snapshot.source.clone())
            .or_else(|| self.document.as_ref().map(|document| document.path.clone()))
            .unwrap_or_else(|| self.source.clone());
        let title = display_path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        window.set_window_title(&title);

        // Canvas publication remains synchronous in pages() so Frame Store pin/drop order stays
        // unchanged. All other child snapshots are published by coordinator events before draw.
        let pages = self.pages(window, cx, prepared_pages);
        let windowed_windows_layout = cfg!(target_os = "windows") && !fullscreen;
        let toolbar = self.toolbar.clone().cached(
            gpui_kit::StyleRefinement::default()
                .w_full()
                .h(px(crate::gpui_port::components::TOOLBAR_HEIGHT)),
        );
        let controls_row = if fullscreen || windowed_windows_layout {
            div()
                .w_full()
                .h(px(crate::gpui_port::components::TOOLBAR_HEIGHT))
                .child(toolbar)
                .into_any_element()
        } else {
            // Keep the non-Windows inset outside the cached root. The cached Toolbar receives
            // the remaining width and can fill it without overflowing the parent allocation.
            div()
                .h(px(crate::gpui_port::components::TOOLBAR_HEIGHT))
                .mx(px(8.))
                .child(toolbar)
                .into_any_element()
        };
        let progress_row = self.render_progress_row(fullscreen, overlay_visible);
        let (delete_dialog, range_dialog) = self.render_confirmation_dialogs();
        let fullscreen_activity = self.render_fullscreen_activity(fullscreen, top_hover_end, cx);
        let pages =
            self.render_canvas_pages(pages, fullscreen, retained_book_display, cx.entity(), cx);
        self.render_canvas_root(
            ViewerCanvasRootInput {
                pages,
                controls_row,
                progress_row,
                fullscreen_activity,
                delete_dialog,
                range_dialog,
                fullscreen,
                overlay_visible,
                viewport_height,
            },
            cx,
        )
    }
}

impl ViewerWindow {
    fn render_confirmation_dialogs(&self) -> (Option<AnyElement>, Option<AnyElement>) {
        let visible = self.delete_book_dialog_open || self.page_range_dialog_open;
        let dialogs = visible.then(|| {
            self.dialogs
                .clone()
                .cached(
                    gpui_kit::StyleRefinement::default()
                        .absolute()
                        .inset_0()
                        .size_full(),
                )
                .into_any_element()
        });
        (dialogs, None)
    }

    fn render_progress_row(&self, fullscreen: bool, overlay_visible: bool) -> Option<AnyElement> {
        (!fullscreen || overlay_visible).then(|| self.progress_row.clone().into_any_element())
    }
    fn prepare_window_render_state(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (bool, f32, f32, bool) {
        if self.title_selection_activation_subscription.is_none() {
            self.title_selection_activation_subscription =
                Some(cx.observe_window_activation(window, |this, window, cx| {
                    if window.is_window_active() && this.reload_app_settings_if_changed() {
                        cx.notify();
                    }
                    if !window.is_window_active() {
                        this.dialogs.update(cx, |dialogs, _| dialogs.reset_keys());
                        if this.title_selection_dragging {
                            this.title_selection_dragging = false;
                            cx.notify();
                        }
                    }
                }));
        }
        #[cfg(target_os = "windows")]
        crate::platform::windows_window::install_caption_keyboard_menu_handler(
            window,
            !self.delete_book_dialog_open && !self.page_range_dialog_open,
        );
        #[cfg(windows)]
        crate::platform::windows_window::sync_native_titlebar_theme(
            window,
            crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Surface),
            crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::SurfaceForeground),
            &mut self.native_titlebar_colors,
        );

        self.release_pending_frame_images(window);
        let fullscreen = window.is_fullscreen();
        if !fullscreen && let Some(position) = self.startup_outer_position {
            #[cfg(windows)]
            {
                self.startup_outer_position_adjustment_attempts = self
                    .startup_outer_position_adjustment_attempts
                    .saturating_add(1);
                let adjustment =
                    crate::platform::windows_window::set_outer_window_position(window, position);
                if matches!(
                    adjustment,
                    crate::platform::windows_window::StartupRestoreRectAdjustment::Applied
                ) || self.startup_outer_position_adjustment_attempts >= 10
                {
                    self.startup_outer_position = None;
                } else {
                    self.schedule_render_followup(cx);
                }
            }
            #[cfg(not(windows))]
            {
                let _ = position;
                self.startup_outer_position = None;
            }
        }
        let mut restored_fullscreen_windowed_rect = false;
        if !fullscreen && let Some(rect) = self.pending_fullscreen_windowed_rect {
            #[cfg(windows)]
            {
                self.fullscreen_windowed_rect_adjustment_attempts = self
                    .fullscreen_windowed_rect_adjustment_attempts
                    .saturating_add(1);
                let adjustment =
                    crate::platform::windows_window::apply_outer_window_rect_once(window, rect);
                match adjustment {
                    crate::platform::windows_window::FullscreenWindowedRectAdjustment::Applied => {
                        self.pending_fullscreen_windowed_rect = None;
                        restored_fullscreen_windowed_rect = true;
                        self.last_window_rect = Some((rect[0], rect[1], rect[2], rect[3]));
                        self.last_window_maximized = Some(false);
                    }
                    crate::platform::windows_window::FullscreenWindowedRectAdjustment::Invalid => {
                        self.pending_fullscreen_windowed_rect = None;
                    }
                    crate::platform::windows_window::FullscreenWindowedRectAdjustment::Retry
                        if self.fullscreen_windowed_rect_adjustment_attempts
                            >= FULLSCREEN_WINDOWED_RECT_MAX_ATTEMPTS =>
                    {
                        tracing::warn!(
                            attempts = self.fullscreen_windowed_rect_adjustment_attempts,
                            "viewer.fullscreen_windowed_rect.restore.give_up"
                        );
                        self.pending_fullscreen_windowed_rect = None;
                    }
                    crate::platform::windows_window::FullscreenWindowedRectAdjustment::Retry => {
                        self.schedule_render_followup(cx);
                    }
                }
            }
            #[cfg(not(windows))]
            {
                let _ = rect;
                self.pending_fullscreen_windowed_rect = None;
            }
        }
        let bounds = window.bounds();
        if !fullscreen {
            self.last_window_maximized = Some(window.is_maximized());
            if !window.is_maximized() && !restored_fullscreen_windowed_rect {
                #[cfg(windows)]
                let outer_rect = crate::platform::windows_window::outer_window_rect(window);
                #[cfg(not(windows))]
                let outer_rect = None;
                let (x, y) = outer_rect
                    .map(|rect| (rect[0], rect[1]))
                    .unwrap_or((bounds.origin.x / px(1.), bounds.origin.y / px(1.)));
                self.last_window_rect = Some((
                    x,
                    y,
                    bounds.size.width / px(1.),
                    bounds.size.height / px(1.),
                ));
            }
        }
        if !fullscreen && let Some([x, y, w, h]) = self.startup_restore_rect {
            #[cfg(windows)]
            {
                self.startup_restore_rect_adjustment_attempts = self
                    .startup_restore_rect_adjustment_attempts
                    .saturating_add(1);
                let adjustment =
                    crate::platform::windows_window::adjust_maximized_viewer_restore_rect(
                        window,
                        [x, y, w, h],
                    );
                if matches!(
                    adjustment,
                    crate::platform::windows_window::StartupRestoreRectAdjustment::Applied
                ) || self.startup_restore_rect_adjustment_attempts >= 10
                {
                    self.startup_restore_rect = None;
                } else {
                    self.schedule_render_followup(cx);
                }
            }
            #[cfg(not(windows))]
            {
                let _ = (x, y, w, h);
                self.startup_restore_rect = None;
            }
        }
        let (_, top_hover_end, viewport_height, overlay_visible) =
            self.presentation_window_state(window);
        (fullscreen, top_hover_end, viewport_height, overlay_visible)
    }
}
