use super::*;

pub(super) struct ViewerCanvasRootInput {
    pub(super) pages: AnyElement,
    pub(super) controls_row: AnyElement,
    pub(super) progress_row: Option<AnyElement>,
    pub(super) fullscreen_activity: Option<AnyElement>,
    pub(super) delete_dialog: Option<AnyElement>,
    pub(super) range_dialog: Option<AnyElement>,
    pub(super) fullscreen: bool,
    pub(super) overlay_visible: bool,
    pub(super) viewport_height: f32,
}

impl ViewerWindow {
    pub(super) fn render_canvas_pages(
        &self,
        pages: AnyElement,
        fullscreen: bool,
        retained_book_display: bool,
        context_view: Entity<Self>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut pages_content = div()
            .id("gpui-viewer-content")
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .min_w(px(0.))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| window.focus(&this.focus, cx)),
            );
        if self.help_visible {
            pages_content = pages_content.child(
                self.help.clone().cached(
                    gpui_kit::StyleRefinement::default()
                        .absolute()
                        .inset_0()
                        .size_full(),
                ),
            );
        }
        pages_content = pages_content.child(pages);
        let pages_content = if fullscreen {
            pages_content
        } else {
            pages_content.mx(px(8.))
        };
        if retained_book_display || self.slideshow_active() {
            pages_content.into_any_element()
        } else {
            pages_content
                .context_menu(move |menu, window, cx| {
                    let dismiss_view = context_view.downgrade();
                    let subscription = cx.subscribe_self(move |_, _: &DismissEvent, cx| {
                        let _ = dismiss_view.update(cx, |this, _| {
                            this.active_filter_context_menu = None;
                        });
                    });
                    let args = context_view.read_with(cx, |this, _| {
                        this.context_menu_args(None, context_view.downgrade())
                    });
                    let menu_entity = cx.entity().downgrade();
                    let open_view = context_view.clone();
                    open_view.update(cx, |this, cx| {
                        this.context_menu_dismiss_subscription = Some(subscription);
                        this.active_filter_context_menu = Some((menu_entity, args.clone()));
                        this.request_filter_state(cx);
                    });
                    add_viewer_context_menu(menu, args, window, cx)
                })
                .into_any_element()
        }
    }

    pub(super) fn render_canvas_root(
        &self,
        input: ViewerCanvasRootInput,
        cx: &mut Context<Self>,
    ) -> Div {
        let ViewerCanvasRootInput {
            pages,
            controls_row,
            progress_row,
            fullscreen_activity,
            delete_dialog,
            range_dialog,
            fullscreen,
            overlay_visible,
            viewport_height,
        } = input;
        let mut root = if fullscreen {
            // Scrollable omits placement from its outer wrapper, so anchor the viewport here.
            let overlay_background =
                crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Surface)
                    .alpha(1.0);
            let top_overlay_height = (VIEWER_FULLSCREEN_TOP_MARGIN
                + crate::gpui_port::components::TOOLBAR_HEIGHT)
                .min(viewport_height);
            let bottom_overlay_height = VIEWER_FULLSCREEN_PROGRESS_HEIGHT.min(viewport_height);
            // Match Public's top_overlay_rect and bottom_overlay_rect; paint both backplates first.
            let fullscreen_controls_layer = div()
                .absolute()
                .inset_0()
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .h(px(top_overlay_height))
                        .bg(overlay_background),
                )
                .child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .right_0()
                        .h(px(bottom_overlay_height))
                        .bg(overlay_background),
                )
                .child(
                    div()
                        .absolute()
                        .top(px(VIEWER_FULLSCREEN_TOP_MARGIN))
                        .left_0()
                        .right_0()
                        .h(px(crate::gpui_port::components::TOOLBAR_HEIGHT))
                        .child(controls_row),
                );
            div()
                .size_full()
                .relative()
                .flex()
                .flex_col()
                .child(pages)
                .children(overlay_visible.then_some(fullscreen_controls_layer))
                .children(progress_row)
        } else {
            div()
                .size_full()
                .relative()
                .flex()
                .flex_col()
                .child(controls_row)
                .child(pages)
                .children(progress_row)
        };
        let viewer_wheel_capture = {
            let viewer = cx.entity();
            gpui_kit::canvas(
                |_, _, _| (),
                move |_, _, window, _| {
                    let viewer = viewer.clone();
                    window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                        if !phase.capture() {
                            return;
                        }
                        viewer.update(cx, |this, cx| {
                            let selection_auto_scroll = this.title_selection_dragging
                                && event.source == ScrollSource::Pointer
                                && matches!(
                                    &event.delta,
                                    ScrollDelta::Pixels(delta)
                                        if delta.x == px(0.) && delta.y != px(0.)
                                );
                            if selection_auto_scroll {
                                cx.stop_propagation();
                            } else {
                                this.wheel(event, window, cx);
                            }
                        });
                    });
                },
            )
            .absolute()
            .inset_0()
        };
        root = root
            .bg(crate::gpui_port::theme::color(
                cx,
                crate::gpui_port::theme::UiColor::Background,
            ))
            .text_color(crate::gpui_port::theme::color(
                cx,
                crate::gpui_port::theme::UiColor::Foreground,
            ))
            .track_focus(&self.focus)
            .key_context(
                if self.delete_book_dialog_open || self.page_range_dialog_open {
                    crate::gpui_port::components::CONFIRMATION_KEY_CONTEXT
                } else {
                    VIEWER_KEY_CONTEXT
                },
            )
            .on_action(cx.listener(|this, action: &ViewerShortcut, window, cx| {
                this.dispatch_shortcut(action, window, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.title_selection_dragging = false),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.title_selection_dragging = false),
            )
            .on_action(
                cx.listener(|this, _: &gpui_kit::base::actions::Cancel, _, cx| {
                    this.title_selection_dragging = false;
                    cx.stop_propagation();
                }),
            )
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if this.delete_book_dialog_open || this.page_range_dialog_open {
                    this.keyboard(event, window, cx);
                } else if this.dialogs.read(cx).contains_key(&event.keystroke.key) {
                    cx.stop_propagation();
                }
            }))
            .capture_key_up(cx.listener(|this, event: &gpui_kit::KeyUpEvent, _, cx| {
                if this
                    .dialogs
                    .update(cx, |dialogs, _| dialogs.release_key(&event.keystroke.key))
                    || this.delete_book_dialog_open
                    || this.page_range_dialog_open
                {
                    cx.stop_propagation();
                }
            }))
            .on_key_down(cx.listener(|this, ev, window, cx| this.keyboard(ev, window, cx)))
            .children(delete_dialog)
            .children(range_dialog)
            .children(fullscreen_activity)
            .child(viewer_wheel_capture);
        #[cfg(debug_assertions)]
        let root = root.children(self.cache_overlay.clone());
        root
    }
}
