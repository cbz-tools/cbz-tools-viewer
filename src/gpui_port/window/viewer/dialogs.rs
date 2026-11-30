use super::*;
use std::ops::Deref;

#[derive(Clone, PartialEq)]
pub(super) struct ViewerDialogsInput {
    pub(super) delete_name: String,
    pub(super) delete_viewport_height: f32,
    pub(super) delete_content_max_height: f32,
    pub(super) language: UiLanguage,
    pub(super) delete_book_dialog_open: bool,
    pub(super) delete_book_choice: ViewerDeleteChoice,
    pub(super) page_range_dialog_open: bool,
    pub(super) page_range_delete_choice: PageRangeDeleteChoice,
    pub(super) delete_start: Option<u32>,
    pub(super) delete_end: Option<u32>,
    pub(super) page_range_rebuild_in_flight: bool,
    pub(super) page_range_confirm_enabled: bool,
    pub(super) page_range_delete_error: Option<String>,
}

pub(super) struct ViewerDialogFocusHandles {
    pub(super) delete_and_close: FocusHandle,
    pub(super) delete_and_next: FocusHandle,
    pub(super) delete_cancel: FocusHandle,
    pub(super) delete_title_close: FocusHandle,
    pub(super) range_confirm: FocusHandle,
    pub(super) range_cancel: FocusHandle,
    pub(super) range_title_close: FocusHandle,
}

pub(super) struct ViewerDialogs {
    viewer: WeakEntity<ViewerWindow>,
    input: ViewerDialogsInput,
    modal_focus_scope: FocusHandle,
    delete_and_close_focus: FocusHandle,
    delete_and_next_focus: FocusHandle,
    delete_cancel_focus: FocusHandle,
    delete_title_close_focus: FocusHandle,
    range_confirm_focus: FocusHandle,
    range_cancel_focus: FocusHandle,
    range_title_close_focus: FocusHandle,
    key_capture: crate::gpui_port::components::DialogKeyCapture,
}

impl Deref for ViewerDialogs {
    type Target = ViewerDialogsInput;

    fn deref(&self) -> &Self::Target {
        &self.input
    }
}

impl ViewerDialogs {
    pub(super) fn new(
        viewer: WeakEntity<ViewerWindow>,
        input: ViewerDialogsInput,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            viewer,
            input,
            modal_focus_scope: cx.focus_handle(),
            delete_and_close_focus: cx.focus_handle(),
            delete_and_next_focus: cx.focus_handle(),
            delete_cancel_focus: cx.focus_handle(),
            delete_title_close_focus: cx.focus_handle(),
            range_confirm_focus: cx.focus_handle(),
            range_cancel_focus: cx.focus_handle(),
            range_title_close_focus: cx.focus_handle(),
            key_capture: Default::default(),
        }
    }

    pub(super) fn update_input(&mut self, input: ViewerDialogsInput, cx: &mut Context<Self>) {
        if self.input != input {
            self.input = input;
            cx.notify();
        }
    }

    pub(super) fn invalidate_theme(&mut self, cx: &mut Context<Self>) {
        cx.notify();
    }

    pub(super) fn focus_handles(&self) -> ViewerDialogFocusHandles {
        ViewerDialogFocusHandles {
            delete_and_close: self.delete_and_close_focus.clone(),
            delete_and_next: self.delete_and_next_focus.clone(),
            delete_cancel: self.delete_cancel_focus.clone(),
            delete_title_close: self.delete_title_close_focus.clone(),
            range_confirm: self.range_confirm_focus.clone(),
            range_cancel: self.range_cancel_focus.clone(),
            range_title_close: self.range_title_close_focus.clone(),
        }
    }

    pub(super) fn sync_focus(
        &mut self,
        window: &mut Window,
        viewer_focus: &FocusHandle,
        input: &ViewerDialogsInput,
        cx: &mut Context<Self>,
    ) {
        let delete_dialog_has_focus = self.delete_and_close_focus.is_focused(window)
            || self.delete_and_next_focus.is_focused(window)
            || self.delete_cancel_focus.is_focused(window)
            || self.delete_title_close_focus.is_focused(window);
        let range_dialog_has_focus = self.range_confirm_focus.is_focused(window)
            || self.range_cancel_focus.is_focused(window)
            || self.range_title_close_focus.is_focused(window);
        if input.delete_book_dialog_open
            && !input.page_range_dialog_open
            && !delete_dialog_has_focus
        {
            let initial_focus = match input.delete_book_choice {
                ViewerDeleteChoice::DeleteAndClose => &self.delete_and_close_focus,
                ViewerDeleteChoice::DeleteAndNext => &self.delete_and_next_focus,
                ViewerDeleteChoice::Cancel => &self.delete_cancel_focus,
            };
            window.focus(initial_focus, cx);
        } else if input.page_range_dialog_open && !range_dialog_has_focus {
            let initial_focus =
                if input.page_range_delete_error.is_some() && !input.page_range_confirm_enabled {
                    &self.range_cancel_focus
                } else {
                    &self.range_confirm_focus
                };
            window.focus(initial_focus, cx);
        } else if !input.delete_book_dialog_open
            && !input.page_range_dialog_open
            && (delete_dialog_has_focus || range_dialog_has_focus)
        {
            window.focus(viewer_focus, cx);
        }
    }

    pub(super) fn contains_key(&self, key: &str) -> bool {
        self.key_capture.contains(key)
    }

    pub(super) fn press_key(&mut self, event: &KeyDownEvent) -> bool {
        self.key_capture.press(event)
    }

    pub(super) fn release_key(&mut self, key: &str) -> bool {
        self.key_capture.release(key)
    }

    pub(super) fn reset_keys(&mut self) {
        self.key_capture = Default::default();
    }

    fn render_confirmation_dialogs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let delete_dialog = self.render_delete_book_confirmation_dialog(cx);
        let range_dialog = self.render_page_range_confirmation_dialog(cx);
        div()
            .absolute()
            .inset_0()
            .children(delete_dialog)
            .children(range_dialog)
    }

    fn render_delete_book_confirmation_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.delete_book_dialog_open.then(|| {
            let title = tr(self.language, TextKey::DeleteConfirmTitle);
            let question = tr(self.language, TextKey::DeleteQuestion)
                .replacen("{}", &self.delete_name, 1);
            let close_label = tr(self.language, TextKey::Delete);
            let next_label = tr(self.language, TextKey::DeleteAndNextBook);
            let viewer = self.viewer.clone();
            let close_button = crate::gpui_port::components::icon_button(
                Button::new("viewer-delete-title-close")
                    .accessibility_label(tr(self.language, TextKey::Close))
                    .track_focus(&self.delete_title_close_focus)
                    .child(dialog_close_icon(14., cx)),
                22.,
            )
            .on_click(move |_event: &ClickEvent, window: &mut Window, cx: &mut App| {
                let _ = viewer.update(cx, |this, cx| {
                    this.activate_delete_book_choice(ViewerDeleteChoice::Cancel, window, cx);
                });
            });
            let viewer = self.viewer.clone();
            let close_action = move |_event: &ClickEvent, window: &mut Window, cx: &mut App| {
                let _ = viewer.update(cx, |this, cx| {
                    this.activate_delete_book_choice(
                        ViewerDeleteChoice::DeleteAndClose,
                        window,
                        cx,
                    );
                });
            };
            let viewer = self.viewer.clone();
            let next_action = move |_event: &ClickEvent, window: &mut Window, cx: &mut App| {
                let _ = viewer.update(cx, |this, cx| {
                    this.activate_delete_book_choice(
                        ViewerDeleteChoice::DeleteAndNext,
                        window,
                        cx,
                    );
                });
            };
            let viewer = self.viewer.clone();
            let cancel_action = move |_event: &ClickEvent, window: &mut Window, cx: &mut App| {
                let _ = viewer.update(cx, |this, cx| {
                    this.activate_delete_book_choice(ViewerDeleteChoice::Cancel, window, cx);
                });
            };
            let choices = crate::gpui_port::components::dialog_actions()
                .child(crate::gpui_port::components::dialog_action_button_with_focus(
                    "delete-book-close",
                    132.,
                    close_label,
                    self.delete_book_choice == ViewerDeleteChoice::DeleteAndClose,
                    crate::gpui_port::components::DialogActionVariant::Danger,
                    false,
                    Some(&self.delete_and_close_focus),
                    cx,
                    close_action,
                ))
                .child(crate::gpui_port::components::dialog_action_button_with_focus(
                    "delete-book-next",
                    132.,
                    next_label,
                    self.delete_book_choice == ViewerDeleteChoice::DeleteAndNext,
                    crate::gpui_port::components::DialogActionVariant::Danger,
                    false,
                    Some(&self.delete_and_next_focus),
                    cx,
                    next_action,
                ))
                .child(crate::gpui_port::components::dialog_action_button_with_focus(
                    "delete-book-cancel",
                    132.,
                    tr(self.language, TextKey::Cancel),
                    self.delete_book_choice == ViewerDeleteChoice::Cancel,
                    crate::gpui_port::components::DialogActionVariant::Secondary,
                    false,
                    Some(&self.delete_cancel_focus),
                    cx,
                    cancel_action,
                ));
            crate::gpui_port::components::modal_input_barrier(
                div()
                    .id("viewer-delete-dialog-overlay")
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgba(0x00000066))
                    .track_focus(&self.modal_focus_scope)
                    .child(
                        crate::gpui_port::components::dialog_surface(520., cx)
                            .max_h(px(self.delete_viewport_height))
                            .flex()
                            .flex_col()
                            .child(crate::gpui_port::components::dialog_header(
                                title,
                                close_button,
                                cx,
                            ))
                            .child(
                                crate::gpui_port::components::dialog_body(cx)
                                    .mt(px(8.))
                                    .flex()
                                    .flex_col()
                                    .min_h(px(0.))
                                    .child(
                                        div()
                                            .max_h(px(self.delete_content_max_height))
                                            .overflow_y_scrollbar()
                                            .flex()
                                            .flex_col()
                                            .min_h(px(0.))
                                            .flex_shrink(1.)
                                            .child(
                                                div()
                                                    .w_full()
                                                    .min_w(px(0.))
                                                    .flex()
                                                    .items_start()
                                                    .gap(px(8.))
                                                    .child(
                                                        div()
                                                            .w(px(22.))
                                                            .h(px(22.))
                                                            .flex_shrink_0()
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .child(crate::gpui_port::components::icon(
                                                                AssetIconName::Trash,
                                                                22.,
                                                                crate::gpui_port::theme::color(
                                                                    cx,
                                                                    crate::gpui_port::theme::UiColor::Destructive,
                                                                ),
                                                            )),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .min_w(px(0.))
                                                            .child(question),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .mt(px(8.))
                                                    .text_sm()
                                                    .text_color(crate::gpui_port::theme::color(
                                                        cx,
                                                        crate::gpui_port::theme::UiColor::MutedForeground,
                                                    ))
                                                    .child(tr(self.language, TextKey::IrreversibleActionNote)),
                                            ),
                                    )
                                    .child(choices),
                            ),
                    ),
            )
            .into_any_element()
        })
    }

    fn render_page_range_confirmation_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.page_range_dialog_open.then(|| {
            let start = self
                .delete_start
                .unwrap_or(0)
                .min(self.delete_end.unwrap_or(0))
                + 1;
            let end = self
                .delete_start
                .unwrap_or(0)
                .max(self.delete_end.unwrap_or(0))
                + 1;
            let pages_label = if start == end {
                format!("p.{start}")
            } else {
                format!("p.{start}-{end}")
            };
            let question = if self.page_range_rebuild_in_flight {
                tr(self.language, TextKey::DeleteRangeProcessing)
            } else {
                tr(self.language, TextKey::DeleteRangeConfirmQuestion)
            };
            let rebuilding = self.page_range_rebuild_in_flight;
            let viewer = self.viewer.clone();
            let range_close_button = crate::gpui_port::components::icon_button(
                Button::new("viewer-page-range-title-close")
                    .accessibility_label(tr(self.language, TextKey::Close))
                    .track_focus(&self.range_title_close_focus)
                    .disabled(rebuilding)
                    .child(dialog_close_icon(14., cx)),
                22.,
            )
            .on_click(
                move |_event: &ClickEvent, window: &mut Window, cx: &mut App| {
                    let _ = viewer.update(cx, |this, cx| {
                        this.activate_page_range_choice(PageRangeDeleteChoice::Cancel, window, cx);
                    });
                },
            );
            let viewer = self.viewer.clone();
            let confirm_action = move |_event: &ClickEvent, window: &mut Window, cx: &mut App| {
                let _ = viewer.update(cx, |this, cx| {
                    this.activate_page_range_choice(PageRangeDeleteChoice::Confirm, window, cx);
                });
            };
            let viewer = self.viewer.clone();
            let cancel_action = move |_event: &ClickEvent, window: &mut Window, cx: &mut App| {
                let _ = viewer.update(cx, |this, cx| {
                    this.activate_page_range_choice(PageRangeDeleteChoice::Cancel, window, cx);
                });
            };
            let range_choices = crate::gpui_port::components::dialog_actions()
                .justify_start()
                .child(
                    crate::gpui_port::components::dialog_action_button_with_focus(
                        "confirm-page-range-delete",
                        260.,
                        tr(self.language, TextKey::DeleteRangeRebuild),
                        self.page_range_delete_choice == PageRangeDeleteChoice::Confirm,
                        crate::gpui_port::components::DialogActionVariant::Danger,
                        !self.page_range_confirm_enabled,
                        Some(&self.range_confirm_focus),
                        cx,
                        confirm_action,
                    ),
                )
                .child(
                    crate::gpui_port::components::dialog_action_button_with_focus(
                        "cancel-page-range-delete",
                        132.,
                        tr(self.language, TextKey::Cancel),
                        self.page_range_delete_choice == PageRangeDeleteChoice::Cancel,
                        crate::gpui_port::components::DialogActionVariant::Secondary,
                        rebuilding,
                        Some(&self.range_cancel_focus),
                        cx,
                        cancel_action,
                    ),
                );
            div()
                .id("viewer-page-range-dialog-overlay")
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .right_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x00000066))
                .track_focus(&self.modal_focus_scope)
                .child(
                    crate::gpui_port::components::dialog_surface(560., cx)
                        .flex()
                        .flex_col()
                        .child(crate::gpui_port::components::dialog_header(
                            tr(self.language, TextKey::DeleteRangeConfirmTitle),
                            range_close_button,
                            cx,
                        ))
                        .child(
                            crate::gpui_port::components::dialog_body(cx)
                                .mt(px(8.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .child(crate::gpui_port::components::icon(
                                            AssetIconName::Trash,
                                            22.,
                                            crate::gpui_port::theme::color(
                                                cx,
                                                crate::gpui_port::theme::UiColor::Destructive,
                                            ),
                                        ))
                                        .child(div().child(question)),
                                )
                                .child(
                                    div()
                                        .mt(px(8.))
                                        .text_sm()
                                        .text_color(crate::gpui_port::theme::color(
                                            cx,
                                            crate::gpui_port::theme::UiColor::MutedForeground,
                                        ))
                                        .child(pages_label),
                                )
                                .child(
                                    div()
                                        .mt(px(4.))
                                        .text_sm()
                                        .text_color(crate::gpui_port::theme::color(
                                            cx,
                                            crate::gpui_port::theme::UiColor::MutedForeground,
                                        ))
                                        .child(tr(self.language, TextKey::DeleteRangeReplaceNote)),
                                )
                                .child(
                                    div()
                                        .mt(px(4.))
                                        .text_sm()
                                        .text_color(crate::gpui_port::theme::color(
                                            cx,
                                            crate::gpui_port::theme::UiColor::MutedForeground,
                                        ))
                                        .child(tr(self.language, TextKey::DeleteRangeNextBookNote)),
                                )
                                .child(
                                    div()
                                        .mt(px(4.))
                                        .text_sm()
                                        .text_color(crate::gpui_port::theme::color(
                                            cx,
                                            crate::gpui_port::theme::UiColor::MutedForeground,
                                        ))
                                        .child(tr(self.language, TextKey::IrreversibleActionNote)),
                                )
                                .children(self.page_range_delete_error.as_ref().map(|error| {
                                    div()
                                        .mt(px(4.))
                                        .text_sm()
                                        .text_color(crate::gpui_port::theme::color(
                                            cx,
                                            crate::gpui_port::theme::UiColor::Destructive,
                                        ))
                                        .child(error.clone())
                                }))
                                .child(range_choices),
                        ),
                )
                .when(
                    !rebuilding,
                    crate::gpui_port::components::modal_input_barrier,
                )
                .into_any_element()
        })
    }
}

impl Render for ViewerDialogs {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_confirmation_dialogs(cx)
    }
}
