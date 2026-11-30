use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LibraryDialogKind {
    Delete,
    ResetBookSettings,
    UnregisterDirectory,
    AddedHistorySaveFailed,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct LibraryConfirmationPresentation {
    kind: LibraryDialogKind,
    title: String,
    question: String,
    note: String,
    action_label: String,
    details: Option<String>,
    icon_color: u32,
    width: f32,
    confirm_selected: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct LibraryDialogsInput {
    pub(super) language: UiLanguage,
    pub(super) confirmation: Option<LibraryConfirmationPresentation>,
    pub(super) about_open: bool,
    pub(super) viewport_width: f32,
    pub(super) viewport_height: f32,
}

pub(super) struct LibraryDialogsFocus {
    pub(super) confirmation_focus_scope: FocusHandle,
    pub(super) confirmation_action_focus: FocusHandle,
    pub(super) confirmation_cancel_focus: FocusHandle,
    pub(super) confirmation_close_focus: FocusHandle,
    pub(super) about_focus_scope: FocusHandle,
    pub(super) about_title_close_focus: FocusHandle,
    pub(super) about_github_focus: FocusHandle,
    pub(super) about_latest_focus: FocusHandle,
    pub(super) about_close_focus: FocusHandle,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum LibraryDialogsEvent {
    Confirm,
    DiscardAddedHistory,
    CancelConfirmation,
    CloseAbout,
}

pub(super) struct LibraryDialogs {
    input: LibraryDialogsInput,
    confirmation_focus_scope: FocusHandle,
    confirmation_action_focus: FocusHandle,
    confirmation_cancel_focus: FocusHandle,
    confirmation_close_focus: FocusHandle,
    about_focus_scope: FocusHandle,
    about_title_close_focus: FocusHandle,
    about_github_focus: FocusHandle,
    about_latest_focus: FocusHandle,
    about_close_focus: FocusHandle,
}

impl EventEmitter<LibraryDialogsEvent> for LibraryDialogs {}

impl LibraryDialogs {
    pub(super) fn new(input: LibraryDialogsInput, focus: LibraryDialogsFocus) -> Self {
        Self {
            input,
            confirmation_focus_scope: focus.confirmation_focus_scope,
            confirmation_action_focus: focus.confirmation_action_focus,
            confirmation_cancel_focus: focus.confirmation_cancel_focus,
            confirmation_close_focus: focus.confirmation_close_focus,
            about_focus_scope: focus.about_focus_scope,
            about_title_close_focus: focus.about_title_close_focus,
            about_github_focus: focus.about_github_focus,
            about_latest_focus: focus.about_latest_focus,
            about_close_focus: focus.about_close_focus,
        }
    }

    pub(super) fn update_input(&mut self, input: LibraryDialogsInput, cx: &mut Context<Self>) {
        if self.input == input {
            return;
        }
        self.input = input;
        cx.notify();
    }

    pub(super) fn sync_confirmation_focus(
        &self,
        pending: bool,
        choice: LibraryConfirmationChoice,
        library_focus: &FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let confirmation_has_focus = self.confirmation_action_focus.is_focused(window)
            || self.confirmation_cancel_focus.is_focused(window)
            || self.confirmation_close_focus.is_focused(window);
        if pending && !confirmation_has_focus {
            let initial_focus = if choice == LibraryConfirmationChoice::Confirm {
                &self.confirmation_action_focus
            } else {
                &self.confirmation_cancel_focus
            };
            window.focus(initial_focus, cx);
        } else if !pending && confirmation_has_focus {
            window.focus(library_focus, cx);
        }
    }

    fn emit(&self, event: LibraryDialogsEvent, cx: &mut Context<Self>) {
        cx.emit(event);
    }

    fn confirmation(&self, _window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let confirmation = self.input.confirmation.as_ref()?;
        let language = self.input.language;
        let delete_confirmation = confirmation.kind == LibraryDialogKind::Delete;
        let history_save_failed = confirmation.kind == LibraryDialogKind::AddedHistorySaveFailed;
        let viewport_height = (self.input.viewport_height - 16.).max(0.);
        let content_max_height = (viewport_height - 180.).max(0.);
        let (icon, variant) = match confirmation.kind {
            LibraryDialogKind::Delete => (
                AssetIconName::Trash,
                crate::gpui_port::components::DialogActionVariant::Danger,
            ),
            LibraryDialogKind::UnregisterDirectory => (
                AssetIconName::FolderMinus,
                crate::gpui_port::components::DialogActionVariant::Danger,
            ),
            LibraryDialogKind::ResetBookSettings => (
                AssetIconName::RefreshCw,
                crate::gpui_port::components::DialogActionVariant::Primary,
            ),
            LibraryDialogKind::AddedHistorySaveFailed => (
                AssetIconName::TriangleAlert,
                crate::gpui_port::components::DialogActionVariant::Primary,
            ),
        };
        let icon_element =
            crate::gpui_port::components::icon(icon, 22., rgb(confirmation.icon_color));
        let confirm_button = crate::gpui_port::components::dialog_action_button_with_focus(
            "library-confirm-action",
            132.,
            confirmation.action_label.clone(),
            confirmation.confirm_selected,
            variant,
            false,
            Some(&self.confirmation_action_focus),
            cx,
            cx.listener(|this, _, _, cx| this.emit(LibraryDialogsEvent::Confirm, cx)),
        );
        let cancel_button = crate::gpui_port::components::dialog_action_button_with_focus(
            "library-confirm-cancel",
            132.,
            if history_save_failed {
                if language == UiLanguage::Japanese {
                    "保存せず終了"
                } else {
                    "Discard and Exit"
                }
            } else {
                tr(language, TextKey::Cancel)
            },
            !confirmation.confirm_selected,
            crate::gpui_port::components::DialogActionVariant::Secondary,
            false,
            Some(&self.confirmation_cancel_focus),
            cx,
            cx.listener(move |this, _, _, cx| {
                this.emit(
                    if history_save_failed {
                        LibraryDialogsEvent::DiscardAddedHistory
                    } else {
                        LibraryDialogsEvent::CancelConfirmation
                    },
                    cx,
                )
            }),
        );
        let close_button = crate::gpui_port::components::icon_button(
            Button::new("library-confirm-close")
                .accessibility_label(tr(language, TextKey::Close))
                .track_focus(&self.confirmation_close_focus)
                .child(dialog_close_icon(14., cx)),
            22.,
        )
        .on_click(
            cx.listener(|this, _, _, cx| this.emit(LibraryDialogsEvent::CancelConfirmation, cx)),
        );
        let question_row = div()
            .w_full()
            .flex()
            .items_start()
            .gap(px(6.))
            .text_size(px(13.))
            .child(
                div()
                    .w(px(22.))
                    .h(px(22.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon_element),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .child(confirmation.question.clone()),
            );
        let details = confirmation.details.clone().map(|path| {
            div()
                .mt(px(3.))
                .min_w(px(0.))
                .text_sm()
                .text_size(px(11.5))
                .text_color(crate::gpui_port::theme::color(
                    cx,
                    crate::gpui_port::theme::UiColor::MutedForeground,
                ))
                .child(path)
                .into_any_element()
        });
        let note = div()
            .mt(px(6.))
            .text_size(px(11.5))
            .text_color(crate::gpui_port::theme::color(
                cx,
                crate::gpui_port::theme::UiColor::MutedForeground,
            ))
            .child(confirmation.note.clone());
        let content = div()
            .flex()
            .flex_col()
            .flex_shrink(1.)
            .min_h(px(0.))
            .child(question_row)
            .children(details)
            .child(note);
        let content = if delete_confirmation {
            content
                .max_h(px(content_max_height))
                .overflow_y_scrollbar()
                .into_any_element()
        } else {
            content.into_any_element()
        };
        Some(
            crate::gpui_port::components::modal_input_barrier(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .track_focus(&self.confirmation_focus_scope)
                    .child(
                        crate::gpui_port::components::dialog_surface(confirmation.width, cx)
                            .when(delete_confirmation, |surface| {
                                surface.max_h(px(viewport_height))
                            })
                            .flex()
                            .flex_col()
                            .child(crate::gpui_port::components::dialog_header(
                                confirmation.title.clone(),
                                close_button,
                                cx,
                            ))
                            .child(
                                crate::gpui_port::components::dialog_body(cx)
                                    .mt(px(8.))
                                    .pt(px(4.))
                                    .pb(px(2.))
                                    .flex()
                                    .flex_col()
                                    .min_h(px(0.))
                                    .child(content)
                                    .child(
                                        crate::gpui_port::components::dialog_actions()
                                            .mt(px(20.))
                                            .group("library-confirm-actions")
                                            .child(confirm_button)
                                            .child(cancel_button),
                                    ),
                            ),
                    ),
            )
            .into_any_element(),
        )
    }

    fn about(&self, _window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.input.about_open {
            return None;
        }
        let language = self.input.language;
        let viewport_width = (self.input.viewport_width - 16.).max(0.);
        let viewport_height = (self.input.viewport_height - 16.).max(0.);
        let body_max_height = (viewport_height - 78.).max(0.);
        let close_event = LibraryDialogsEvent::CloseAbout;
        let close_button = crate::gpui_port::components::icon_button(
            Button::new("about-title-close")
                .accessibility_label(tr(language, TextKey::Close))
                .track_focus(&self.about_title_close_focus)
                .child(dialog_close_icon(14., cx)),
            24.,
        )
        .tooltip(tr(language, TextKey::Close))
        .on_click(cx.listener(move |this, _, _, cx| this.emit(close_event, cx)));
        let icon = about_app_icon().map(|image| {
            img(image)
                .w(px(48.))
                .h(px(48.))
                .object_fit(ObjectFit::Contain)
                .into_any_element()
        });
        let github = Button::new("about-github")
            .secondary()
            .w_full()
            .max_w(px(280.))
            .h(px(30.))
            .label("GitHub")
            .tooltip("Open the CBZ Viewer GitHub page")
            .track_focus(&self.about_github_focus)
            .on_click(cx.listener(|_, _, _, cx| {
                cx.open_url("https://github.com/cbz-tools/cbz-tools-viewer");
            }));
        let latest = Button::new("about-latest-version")
            .secondary()
            .w_full()
            .max_w(px(280.))
            .h(px(30.))
            .label(tr(language, TextKey::AboutLatestVersion))
            .tooltip(tr(language, TextKey::AboutLatestVersion))
            .track_focus(&self.about_latest_focus)
            .on_click(cx.listener(|_, _, _, cx| {
                cx.open_url("https://github.com/cbz-tools/cbz-tools-viewer/releases/latest");
            }));
        let close_action = crate::gpui_port::components::dialog_action_button_with_focus(
            "about-close",
            132.,
            tr(language, TextKey::Close),
            true,
            crate::gpui_port::components::DialogActionVariant::Primary,
            false,
            Some(&self.about_close_focus),
            cx,
            cx.listener(move |this, _, _, cx| this.emit(close_event, cx)),
        );
        Some(
            crate::gpui_port::components::modal_input_barrier(
                div()
                    .id("library-about-dialog-overlay")
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgba(0x00000066))
                    .track_focus(&self.about_focus_scope)
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                        match event.keystroke.key.to_ascii_lowercase().as_str() {
                            "escape" => this.emit(LibraryDialogsEvent::CloseAbout, cx),
                            "tab" => {
                                let handles = [
                                    &this.about_title_close_focus,
                                    &this.about_github_focus,
                                    &this.about_latest_focus,
                                    &this.about_close_focus,
                                ];
                                crate::gpui_port::components::cycle_dialog_focus_handles(
                                    &handles,
                                    event.keystroke.modifiers.shift,
                                    3,
                                    window,
                                    cx,
                                );
                            }
                            _ => {}
                        }
                        cx.stop_propagation();
                    }))
                    .child(
                        crate::gpui_port::components::dialog_surface(380., cx)
                            .max_w(px(viewport_width))
                            .max_h(px(viewport_height))
                            .flex()
                            .flex_col()
                            .child(crate::gpui_port::components::dialog_header(
                                tr(language, TextKey::AboutTitle),
                                close_button,
                                cx,
                            ))
                            .child(
                                crate::gpui_port::components::dialog_body(cx)
                                    .py(px(10.))
                                    .max_h(px(body_max_height))
                                    .overflow_y_scrollbar()
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .gap(px(6.))
                                    .children(icon)
                                    .child(
                                        div()
                                            .text_size(px(18.))
                                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                                            .child("CBZ Viewer"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(crate::gpui_port::theme::color(
                                                cx,
                                                crate::gpui_port::theme::UiColor::MutedForeground,
                                            ))
                                            .child(format!(
                                                "{} {}",
                                                tr(language, TextKey::Version),
                                                env!("CARGO_PKG_VERSION")
                                            )),
                                    )
                                    .child(github)
                                    .child(latest)
                                    .child(
                                        crate::gpui_port::components::dialog_actions()
                                            .mt(px(8.))
                                            .child(close_action),
                                    ),
                            ),
                    ),
            )
            .into_any_element(),
        )
    }
}

impl Render for LibraryDialogs {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.input.confirmation.is_none() && !self.input.about_open {
            return div().w(px(0.)).h(px(0.));
        }
        div()
            .absolute()
            .inset_0()
            .children(self.confirmation(window, cx))
            .children(self.about(window, cx))
    }
}

impl LibraryWindow {
    pub(super) fn library_dialogs_input(&self, window: &Window) -> LibraryDialogsInput {
        let language = self.app_settings.ui_language;
        let confirmation = self.pending_confirmation.as_ref().map(|action| {
            let (kind, title, question, note, action_label, details, icon_color, width) =
                match action {
                    LibraryConfirmation::Delete(indices) => {
                        let label = if indices.len() == 1 {
                            indices
                                .first()
                                .and_then(|&at| self.model.visible_entry(at))
                                .map(|entry| entry.title().to_string())
                                .unwrap_or_else(|| "1".to_owned())
                        } else {
                            let mut file_count = 0usize;
                            let mut folder_count = 0usize;
                            for &at in indices {
                                match self.model.visible_entry(at) {
                                    Some(LibraryEntry::Folder(_) | LibraryEntry::FolderBook(_)) => {
                                        folder_count += 1
                                    }
                                    Some(
                                        LibraryEntry::Archive(_)
                                        | LibraryEntry::ImageFile(_)
                                        | LibraryEntry::VideoFile(_),
                                    ) => file_count += 1,
                                    None => {}
                                }
                            }
                            match (file_count, folder_count) {
                                (0, folders) => tr(language, TextKey::FolderCount).replacen(
                                    "{}",
                                    &folders.to_string(),
                                    1,
                                ),
                                (files, 0) => tr(language, TextKey::FileCount).replacen(
                                    "{}",
                                    &files.to_string(),
                                    1,
                                ),
                                (files, folders) => tr(language, TextKey::FilesAndFoldersCount)
                                    .replacen("{}", &files.to_string(), 1)
                                    .replacen("{}", &folders.to_string(), 1),
                            }
                        };
                        (
                            LibraryDialogKind::Delete,
                            tr(language, TextKey::DeleteConfirmTitle).to_owned(),
                            tr(language, TextKey::DeleteQuestion).replacen("{}", &label, 1),
                            tr(language, TextKey::IrreversibleActionNote).to_owned(),
                            tr(language, TextKey::Delete).to_owned(),
                            None,
                            0xd32f2f,
                            480.,
                        )
                    }
                    LibraryConfirmation::ResetBookSettings(indices) => (
                        LibraryDialogKind::ResetBookSettings,
                        tr(language, TextKey::ClearBookSettings).to_owned(),
                        if indices.len() == 1 {
                            tr(language, TextKey::ClearBookSettingsQuestion).to_owned()
                        } else {
                            tr(language, TextKey::ClearBookSettingsQuestionMultiple).replacen(
                                "{}",
                                &indices.len().to_string(),
                                1,
                            )
                        },
                        tr(language, TextKey::ClearBookSettingsNote).to_owned(),
                        tr(language, TextKey::Reset).to_owned(),
                        None,
                        0x222222,
                        520.,
                    ),
                    LibraryConfirmation::UnregisterDirectory(path) => (
                        LibraryDialogKind::UnregisterDirectory,
                        tr(language, TextKey::UnregisterFolderConfirmTitle).to_owned(),
                        tr(language, TextKey::UnregisterFolderConfirmQuestion).to_owned(),
                        tr(language, TextKey::UnregisterFolderConfirmNote).to_owned(),
                        tr(language, TextKey::UnregisterFolderConfirmAction).to_owned(),
                        Some(path.display().to_string()),
                        0xd32f2f,
                        480.,
                    ),
                    LibraryConfirmation::AddedHistorySaveFailed => (
                        LibraryDialogKind::AddedHistorySaveFailed,
                        if language == UiLanguage::Japanese {
                            "履歴を保存できませんでした".to_owned()
                        } else {
                            "Added History could not be saved".to_owned()
                        },
                        if language == UiLanguage::Japanese {
                            "未保存の履歴変更があります。保存を再試行するか、保存せず終了できます。"
                                .to_owned()
                        } else {
                            "Added History has unsaved changes. Retry saving or exit without saving."
                                .to_owned()
                        },
                        if language == UiLanguage::Japanese {
                            "閉じると、このセッションの未保存変更は破棄されます。"
                                .to_owned()
                        } else {
                            "Exiting without saving discards the unsaved changes from this session."
                                .to_owned()
                        },
                        if language == UiLanguage::Japanese {
                            "保存を再試行"
                        } else {
                            "Retry Save"
                        }
                        .to_owned(),
                        None,
                        0xd32f2f,
                        520.,
                    ),
                };
            LibraryConfirmationPresentation {
                kind,
                title,
                question,
                note,
                action_label,
                details,
                icon_color,
                width,
                confirm_selected: self.confirmation_choice == LibraryConfirmationChoice::Confirm,
            }
        });
        let viewport = window.viewport_size();
        LibraryDialogsInput {
            language,
            confirmation,
            about_open: self.about_dialog_open,
            viewport_width: viewport.width / px(1.),
            viewport_height: viewport.height / px(1.),
        }
    }
}
