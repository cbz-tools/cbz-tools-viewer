use super::*;
use crate::gpui_port::components::{
    centered_dialog_action_row, dialog_action_row, sized_dialog_button,
};
use gpui_kit::component::dialog::DialogEntrance;

#[derive(Clone, Copy, PartialEq, Eq)]
enum LibraryDialogKind {
    Delete,
    ResetBookSettings,
    UnregisterDirectory,
    AddedHistorySaveFailed,
}

struct LibraryConfirmationPresentation {
    kind: LibraryDialogKind,
    title: String,
    question: String,
    note: String,
    action_label: String,
    details: Option<String>,
    icon_color: u32,
    width: f32,
}

impl LibraryConfirmation {
    fn presentation(&self, language: UiLanguage) -> LibraryConfirmationPresentation {
        let (kind, title, question, note, action_label, details, icon_color, width) = match self {
            Self::Delete(targets) => {
                let label = if targets.len() == 1 {
                    targets[0].title.clone()
                } else {
                    let folder_count = targets
                        .iter()
                        .filter(|target| target.kind.is_directory())
                        .count();
                    let file_count = targets.len() - folder_count;
                    match (file_count, folder_count) {
                        (0, folders) => tr(language, TextKey::FolderCount).replacen(
                            "{}",
                            &folders.to_string(),
                            1,
                        ),
                        (files, 0) => {
                            tr(language, TextKey::FileCount).replacen("{}", &files.to_string(), 1)
                        }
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
            Self::ResetBookSettings(targets) => (
                LibraryDialogKind::ResetBookSettings,
                tr(language, TextKey::ClearBookSettings).to_owned(),
                if targets.len() == 1 {
                    tr(language, TextKey::ClearBookSettingsQuestion).to_owned()
                } else {
                    tr(language, TextKey::ClearBookSettingsQuestionMultiple).replacen(
                        "{}",
                        &targets.len().to_string(),
                        1,
                    )
                },
                tr(language, TextKey::ClearBookSettingsNote).to_owned(),
                tr(language, TextKey::Reset).to_owned(),
                None,
                0x222222,
                520.,
            ),
            Self::UnregisterDirectory(path) => (
                LibraryDialogKind::UnregisterDirectory,
                tr(language, TextKey::UnregisterFolderConfirmTitle).to_owned(),
                tr(language, TextKey::UnregisterFolderConfirmQuestion).to_owned(),
                tr(language, TextKey::UnregisterFolderConfirmNote).to_owned(),
                tr(language, TextKey::UnregisterFolderConfirmAction).to_owned(),
                Some(path.clone()),
                0xd32f2f,
                480.,
            ),
            Self::AddedHistorySaveFailed => (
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
                    "閉じると、このセッションの未保存変更は破棄されます。".to_owned()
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
        }
    }
}

impl LibraryWindow {
    pub(super) fn open_library_confirmation(
        &mut self,
        action: LibraryConfirmation,
        cx: &mut Context<Self>,
    ) {
        let history = matches!(action, LibraryConfirmation::AddedHistorySaveFailed);
        if self.pending_confirmation.is_some()
            || self.close_after_added_history_save
            || (!history && self.settings_panel.is_some())
        {
            return;
        }
        let action = Rc::new(action);
        let language = self.app_settings.ui_language;
        let parent = cx.weak_entity();
        let handle = self.window_handle;
        self.pending_confirmation = Some(action.clone());
        cx.notify();

        // Open after the triggering menu has dismissed and returned focus.
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, cx| {
                let Some(parent) = parent.upgrade() else {
                    return;
                };
                if !parent.read(cx).confirmation_is_current(&action) {
                    return;
                }
                if window.has_active_dialog(cx) {
                    parent.update(cx, |this, cx| {
                        this.pending_confirmation = None;
                        if !history {
                            this.status =
                                "Close the active dialog and reopen the confirmation.".into();
                        }
                        cx.notify();
                    });
                    return;
                }
                let parent = parent.downgrade();
                let presentation = action.presentation(language);
                let initial_focus = cx.focus_handle();
                let confirm_focus = initial_focus.clone();
                let cancel_focus = cx.focus_handle();
                window.open_dialog(cx, move |shell, _, cx| {
                    let closing_parent = parent.clone();
                    let closing_action = action.clone();
                    let confirm_parent = parent.clone();
                    let confirm_action = action.clone();
                    let cancel_parent = parent.clone();
                    let cancel_action = action.clone();
                    let history = presentation.kind == LibraryDialogKind::AddedHistorySaveFailed;
                    let (icon, danger) = match presentation.kind {
                        LibraryDialogKind::Delete => (AssetIconName::Trash, true),
                        LibraryDialogKind::UnregisterDirectory => {
                            (AssetIconName::FolderMinus, true)
                        }
                        LibraryDialogKind::ResetBookSettings => (AssetIconName::RefreshCw, false),
                        LibraryDialogKind::AddedHistorySaveFailed => {
                            (AssetIconName::TriangleAlert, false)
                        }
                    };
                    let muted = crate::gpui_port::theme::color(
                        cx,
                        crate::gpui_port::theme::UiColor::MutedForeground,
                    );
                    let confirm = sized_dialog_button(Button::new("library-confirm-action"), 132.)
                        .track_focus(&confirm_focus);
                    let confirm = if danger {
                        confirm.danger()
                    } else {
                        confirm.primary()
                    };
                    let action_row = if matches!(
                        presentation.kind,
                        LibraryDialogKind::Delete | LibraryDialogKind::ResetBookSettings
                    ) {
                        centered_dialog_action_row([confirm_focus.clone(), cancel_focus.clone()])
                    } else {
                        dialog_action_row([confirm_focus.clone(), cancel_focus.clone()])
                            .justify_end()
                    };
                    shell
                        .title(presentation.title.clone())
                        .width(px(presentation.width))
                        .centered()
                        .entrance(DialogEntrance::None)
                        .overlay(false)
                        .overlay_closable(false)
                        .on_ok(|_, _, cx| {
                            // Leave Enter to the focused button, including the Kit title X.
                            cx.propagate();
                            false
                        })
                        .on_cancel({
                            let parent = parent.clone();
                            let action = action.clone();
                            move |_, _, cx| {
                                parent.upgrade().is_some_and(|parent| {
                                    parent.read(cx).confirmation_is_current(&action)
                                })
                            }
                        })
                        .on_close(move |_, _, cx| {
                            let _ = closing_parent.update(cx, |this, cx| {
                                if this.confirmation_is_current(&closing_action) {
                                    this.pending_confirmation = None;
                                    cx.notify();
                                }
                            });
                        })
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .pr(px(4.))
                                .text_size(px(13.))
                                .child(
                                    div()
                                        .flex()
                                        .items_start()
                                        .gap(px(6.))
                                        .child(div().flex_shrink_0().child(
                                            crate::gpui_port::components::icon(
                                                icon,
                                                22.,
                                                rgb(presentation.icon_color),
                                            ),
                                        ))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .child(presentation.question.clone()),
                                        ),
                                )
                                .children(presentation.details.clone().map(|details| {
                                    div().text_size(px(11.5)).text_color(muted).child(details)
                                }))
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(muted)
                                        .child(presentation.note.clone()),
                                ),
                        )
                        .footer(
                            action_row
                                .key_context(INFORMATION_DIALOG_BUTTONS)
                                .child(confirm.label(presentation.action_label.clone()).on_click(
                                    move |_, window, cx| {
                                        cx.stop_propagation();
                                        let _ = confirm_parent.update(cx, |this, cx| {
                                            if !this.confirmation_is_current(&confirm_action) {
                                                return;
                                            }
                                            window.close_dialog(cx);
                                            this.pending_confirmation = None;
                                            this.confirm_library_action(
                                                &confirm_action,
                                                window,
                                                cx,
                                            );
                                            cx.notify();
                                        });
                                    },
                                ))
                                .child(
                                    sized_dialog_button(
                                        Button::new("library-confirm-cancel"),
                                        132.,
                                    )
                                    .track_focus(&cancel_focus)
                                    .secondary()
                                    .label(if history {
                                        if language == UiLanguage::Japanese {
                                            "保存せず終了"
                                        } else {
                                            "Discard and Exit"
                                        }
                                    } else {
                                        tr(language, TextKey::Cancel)
                                    })
                                    .on_click(
                                        move |_, window, cx| {
                                            cx.stop_propagation();
                                            let _ = cancel_parent.update(cx, |this, cx| {
                                                if !this.confirmation_is_current(&cancel_action) {
                                                    return;
                                                }
                                                window.close_dialog(cx);
                                                this.pending_confirmation = None;
                                                if history {
                                                    this.discard_added_history_and_close(
                                                        window, cx,
                                                    );
                                                }
                                                cx.notify();
                                            });
                                        },
                                    ),
                                ),
                        )
                });
                window.focus(&initial_focus, cx);
            });
        });
    }

    fn confirmation_is_current(&self, action: &Rc<LibraryConfirmation>) -> bool {
        self.pending_confirmation
            .as_ref()
            .is_some_and(|pending| Rc::ptr_eq(pending, action))
    }
}

impl LibraryWindow {
    pub(super) fn open_about(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_modal_input_blocker() || window.has_active_dialog(cx) {
            return;
        }
        let language = self.app_settings.ui_language;
        // Let the Settings menu finish dismissing before Root records the return focus.
        window.defer(cx, move |window, cx| {
            if window.has_active_dialog(cx) {
                return;
            }
            let initial_focus = cx.focus_handle();
            let close_focus = initial_focus.clone();
            window.open_dialog(cx, move |dialog, _, cx| {
                let icon = about_app_icon().map(|image| {
                    img(image).size(px(48.)).object_fit(ObjectFit::Contain)
                });
                dialog
                    .title(tr(language, TextKey::AboutTitle))
                    .width(px(380.))
                    .centered()
                    .entrance(DialogEntrance::None)
                    .overlay(true)
                    .overlay_closable(false)
                    .child(
                        div()
                            .key_context(INFORMATION_DIALOG_BUTTONS)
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
                            .child(
                                Button::new("about-github")
                                    .secondary()
                                    .w_full()
                                    .max_w(px(280.))
                                    .h(px(30.))
                                    .label("GitHub")
                                    .tooltip("Open the CBZ Viewer GitHub page")
                                    .on_click(|_, _, cx| {
                                        cx.open_url("https://github.com/cbz-tools/cbz-tools-viewer");
                                    }),
                            )
                            .child(
                                Button::new("about-latest-version")
                                    .secondary()
                                    .w_full()
                                    .max_w(px(280.))
                                    .h(px(30.))
                                    .label(tr(language, TextKey::AboutLatestVersion))
                                    .tooltip(tr(language, TextKey::AboutLatestVersion))
                                    .on_click(|_, _, cx| {
                                        cx.open_url("https://github.com/cbz-tools/cbz-tools-viewer/releases/latest");
                                    }),
                            ),
                    )
                    .footer(information_dialog_close(language, &close_focus))
            });
            window.focus(&initial_focus, cx);
        });
    }
}
