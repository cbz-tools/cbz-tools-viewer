use super::*;
use crate::gpui_port::components::{dialog_action_row, sized_dialog_button};
use gpui_kit::component::dialog::{Dialog, DialogEntrance};

pub(super) struct ViewerDeleteDialog {
    pub(super) id: u64,
    pub(super) path: PathBuf,
    pub(super) generation: u64,
    pub(super) revision: crate::domain::page_map::SourceRevision,
    pub(super) request: Option<u64>,
    pub(super) kind: ViewerDeleteKind,
}

pub(super) enum ViewerDeleteKind {
    Book,
    Range {
        low: u32,
        high: u32,
        reopen_page: u32,
        entries: Option<Vec<String>>,
        all_pages_selected: bool,
        error: Option<String>,
    },
}

impl ViewerWindow {
    pub(super) fn open_delete_dialog(
        &mut self,
        dialog: ViewerDeleteDialog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.close_after_reading_session.is_some()
            || self.delete_dialog.is_some()
            || window.has_active_dialog(cx)
        {
            return;
        }
        let id = dialog.id;
        let initial = cx.focus_handle();
        let delete_and_close = cx.focus_handle();
        let cancel_focus = cx.focus_handle();
        let initial_action = match &dialog.kind {
            // Missing archive identity is specific to Private. Keep its existing dismissal focus.
            ViewerDeleteKind::Range {
                entries: None,
                all_pages_selected: false,
                ..
            } => cancel_focus.clone(),
            _ => initial.clone(),
        };
        self.delete_dialog = Some(dialog);
        self.title_selection_dragging = false;
        self.progress_dragging = false;
        self.progress_row
            .update(cx, |row, cx| row.reset_interaction(cx));
        self.wheel_accum = 0.;
        self.begin_explicit_book_change();

        let viewer = cx.weak_entity();
        let primary = initial.clone();
        let cancel = cancel_focus.clone();
        window.open_dialog(cx, move |shell, _, cx| {
            let Some(entity) = viewer.upgrade() else {
                return shell;
            };
            let this = entity.read(cx);
            let Some(dialog) = this.delete_dialog.as_ref().filter(|dialog| dialog.id == id) else {
                return shell;
            };
            render_delete_dialog(
                shell,
                dialog,
                this.app_settings.ui_language,
                &viewer,
                [&delete_and_close, &primary, &cancel],
                cx,
            )
        });
        window.focus(&initial_action, cx);
        cx.notify();
    }

    pub(super) fn dismiss_delete_dialog(&mut self, cx: &mut Context<Self>) {
        if self.delete_dialog.take().is_some() {
            let _ = cx.update_window(self.window_handle, |_, window, cx| window.close_dialog(cx));
            cx.notify();
        }
    }

    pub(super) fn delete_dialog_pending(&self, id: u64) -> bool {
        self.delete_dialog
            .as_ref()
            .is_some_and(|dialog| dialog.request == Some(id))
    }
}

fn render_delete_dialog(
    shell: Dialog,
    dialog: &ViewerDeleteDialog,
    language: UiLanguage,
    viewer: &WeakEntity<ViewerWindow>,
    [delete_and_close, primary_focus, cancel_focus]: [&FocusHandle; 3],
    cx: &App,
) -> Dialog {
    use crate::gpui_port::theme::{UiColor, color};

    let id = dialog.id;
    let pending = dialog.request.is_some();
    let all_pages_selected = matches!(
        &dialog.kind,
        ViewerDeleteKind::Range {
            all_pages_selected: true,
            ..
        }
    );
    let cancel_viewer = viewer.clone();
    let close_viewer = viewer.clone();
    let shell = shell
        .centered()
        .entrance(DialogEntrance::None)
        .overlay(true)
        .overlay_closable(false)
        .close_button(!pending)
        .on_ok(|_, _, cx| {
            // Let GPUI deliver Enter to the focused Kit button.
            cx.propagate();
            false
        })
        .on_cancel(move |_, _, cx| {
            cancel_viewer.upgrade().is_some_and(|entity| {
                entity
                    .read(cx)
                    .delete_dialog
                    .as_ref()
                    .is_some_and(|dialog| dialog.id == id && dialog.request.is_none())
            })
        })
        .on_close(move |_, _, cx| {
            let _ = close_viewer.update(cx, |this, cx| {
                if this
                    .delete_dialog
                    .as_ref()
                    .is_some_and(|dialog| dialog.id == id)
                {
                    this.delete_dialog = None;
                    cx.notify();
                }
            });
        });

    let cancel = viewer.clone();
    let cancel_button = sized_dialog_button(Button::new("viewer-delete-cancel"), 132.)
        .secondary()
        .label(tr(language, TextKey::Cancel))
        .track_focus(cancel_focus)
        .disabled(pending)
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            let _ = cancel.update(cx, |this, cx| {
                if this
                    .delete_dialog
                    .as_ref()
                    .is_some_and(|dialog| dialog.id == id && dialog.request.is_none())
                {
                    this.delete_dialog = None;
                    window.close_dialog(cx);
                    cx.notify();
                }
            });
        });

    let actions = |row: Div| {
        row.capture_key_down(|event, window, cx| {
            // A held press that began while the footer was disabled cannot arm a newly enabled action.
            if event.is_held && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                window.prevent_default();
                cx.stop_propagation();
            }
        })
    };
    let (shell, question, details, actions) = match &dialog.kind {
        ViewerDeleteKind::Book => {
            let name = dialog
                .path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy();
            let question = tr(language, TextKey::DeleteQuestion).replacen("{}", &name, 1);
            let close = viewer.clone();
            let next = viewer.clone();
            let row = if pending {
                div().flex().flex_wrap().gap(px(8.))
            } else {
                dialog_action_row([
                    delete_and_close.clone(),
                    primary_focus.clone(),
                    cancel_focus.clone(),
                ])
            };
            let close_focus = delete_and_close.clone();
            let next_focus = primary_focus.clone();
            let actions = actions(row)
                .justify_center()
                .child(
                    sized_dialog_button(Button::new("viewer-delete-and-close"), 132.)
                        .danger()
                        .label(tr(language, TextKey::Delete))
                        .track_focus(delete_and_close)
                        .disabled(pending)
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            window.focus(&close_focus, cx);
                            let _ = close.update(cx, |this, cx| {
                                this.confirm_delete_book(id, false, window, cx)
                            });
                        }),
                )
                .child(
                    sized_dialog_button(Button::new("viewer-delete-and-next"), 132.)
                        .danger()
                        .label(tr(language, TextKey::DeleteAndNextBook))
                        .track_focus(primary_focus)
                        .disabled(pending)
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            window.focus(&next_focus, cx);
                            let _ = next.update(cx, |this, cx| {
                                this.confirm_delete_book(id, true, window, cx)
                            });
                        }),
                );
            (
                shell
                    .width(px(520.))
                    .title(tr(language, TextKey::DeleteConfirmTitle)),
                question,
                div(),
                actions,
            )
        }
        ViewerDeleteKind::Range {
            low,
            high,
            entries,
            error,
            ..
        } => {
            let start = low + 1;
            let end = high + 1;
            let pages = if start == end {
                format!("p.{start}")
            } else {
                format!("p.{start}-{end}")
            };
            let question = tr(
                language,
                if pending {
                    TextKey::DeleteRangeProcessing
                } else {
                    TextKey::DeleteRangeConfirmQuestion
                },
            );
            let confirm = viewer.clone();
            let confirm_disabled = pending || entries.is_none() || error.is_some();
            let row = if confirm_disabled {
                div().flex().flex_wrap().gap(px(8.))
            } else {
                dialog_action_row([primary_focus.clone(), cancel_focus.clone()])
            };
            let rebuild_focus = primary_focus.clone();
            let actions = actions(row).child(
                sized_dialog_button(Button::new("viewer-delete-range-confirm"), 260.)
                    .danger()
                    .label(tr(language, TextKey::DeleteRangeRebuild))
                    .when(!all_pages_selected, |button| {
                        button.track_focus(primary_focus)
                    })
                    .disabled(confirm_disabled)
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        window.focus(&rebuild_focus, cx);
                        let _ =
                            confirm.update(cx, |this, cx| this.confirm_page_range_delete(id, cx));
                    }),
            );
            let details = div()
                .child(pages)
                .child(
                    div()
                        .mt(px(4.))
                        .child(tr(language, TextKey::DeleteRangeReplaceNote)),
                )
                .child(
                    div()
                        .mt(px(4.))
                        .child(tr(language, TextKey::DeleteRangeNextBookNote)),
                );
            (
                shell
                    .width(px(560.))
                    .title(tr(language, TextKey::DeleteRangeConfirmTitle)),
                question.to_owned(),
                details,
                actions,
            )
        }
    };
    let error = match &dialog.kind {
        ViewerDeleteKind::Range { error, .. } => error.clone(),
        ViewerDeleteKind::Book => None,
    };
    shell
        .child(
            div()
                // Keep Enter inert on open when the full range cannot be deleted.
                // Focusing the body prevents Kit from focusing the first button.
                .when(all_pages_selected, |body| {
                    body.track_focus(primary_focus).tab_stop(false)
                })
                .flex()
                .items_start()
                .gap(px(8.))
                .child(
                    div()
                        .flex_shrink_0()
                        .child(crate::gpui_port::components::icon(
                            AssetIconName::Trash,
                            22.,
                            color(cx, UiColor::Destructive),
                        )),
                )
                .child(div().min_w(px(0.)).child(question)),
        )
        .child(
            div()
                .mt(px(8.))
                .text_sm()
                .text_color(color(cx, UiColor::MutedForeground))
                .child(details)
                .child(tr(language, TextKey::IrreversibleActionNote))
                .children(error.map(|error| {
                    div()
                        .mt(px(4.))
                        .text_color(color(cx, UiColor::Destructive))
                        .child(error)
                })),
        )
        .footer(actions.child(cancel_button))
}
