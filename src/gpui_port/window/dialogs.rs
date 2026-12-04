use super::*;
#[derive(Clone)]
pub(super) struct PropertyRow {
    pub(super) label: String,
    pub(super) value: String,
    pub(super) copy_value: bool,
    pub(super) height_lines: usize,
}

pub(super) const PROPERTY_LINE_HEIGHT: f32 = 18.;

// Leave Enter to the focused button instead of the enclosing Dialog's Confirm action.
pub(super) const INFORMATION_DIALOG_BUTTONS: &str = "LibraryInformationDialogButtons";

pub(super) fn information_dialog_close(
    language: UiLanguage,
    focus: &FocusHandle,
) -> impl IntoElement {
    div()
        .key_context(INFORMATION_DIALOG_BUTTONS)
        .flex()
        .justify_end()
        .child(
            crate::gpui_port::components::sized_dialog_button(Button::new("close"), 132.)
                .primary()
                .track_focus(focus)
                .label(tr(language, TextKey::Close))
                .on_click(|_, window, cx| window.close_dialog(cx)),
        )
}

pub(super) fn property_rows(rows: &[PropertyRow], language: UiLanguage) -> Div {
    let mut content = div()
        .key_context(INFORMATION_DIALOG_BUTTONS)
        .w_full()
        .flex()
        .flex_col()
        .gap(px(2.));
    for (index, row) in rows.iter().enumerate() {
        let row_height = PROPERTY_LINE_HEIGHT * row.height_lines as f32;
        let mut row_view = div()
            .w_full()
            .h(px(row_height))
            .flex_shrink_0()
            .flex()
            .items_start()
            .gap(px(8.))
            .child(
                div()
                    .w(px(72.))
                    .flex_shrink_0()
                    .text_size(px(12.))
                    .line_height(px(PROPERTY_LINE_HEIGHT))
                    .whitespace_nowrap()
                    .child(row.label.clone()),
            )
            .child(
                div().flex_1().min_w_0().child(
                    div()
                        .max_w(px(244.))
                        .whitespace_normal()
                        .line_clamp(row.height_lines)
                        .text_ellipsis()
                        .text_size(px(12.))
                        .line_height(px(PROPERTY_LINE_HEIGHT))
                        .child(row.value.clone()),
                ),
            );
        if row.copy_value {
            let copy = row.value.clone();
            row_view = row_view.child(
                Button::new(("copy-property", index))
                    .w(px(74.))
                    .flex_shrink_0()
                    .h(px(PROPERTY_LINE_HEIGHT))
                    .label(tr(language, TextKey::Copy))
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                    }),
            );
        } else {
            row_view = row_view.child(div().w(px(74.)).flex_shrink_0());
        }
        content = content.child(row_view);
    }
    content
}

// A focused button uses Kit's own Enter/Space activation.
const EDIT_DIALOG_BUTTONS: &str = "LibraryEditDialogButtons";

pub(super) struct RenameWindow {
    pub(super) parent: WeakEntity<LibraryWindow>,
    pub(super) target_path: PathBuf,
    pub(super) target_book_id: BookId,
    pub(super) target_revision: SourceRevision,
    pub(super) physical_target: LibraryPathIdentity,
    pub(super) input: Entity<InputState>,
    pub(super) _input_subscription: Subscription,
    pub(super) language: UiLanguage,
    pub(super) invalid_stem: bool,
}

pub(super) fn edit_dialog_title(language: UiLanguage, key: TextKey, cx: &App) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .child(div().min_w_0().child(tr(language, key)))
        .child(
            div()
                .key_context(EDIT_DIALOG_BUTTONS)
                .flex_shrink_0()
                .child(
                    Button::new("close")
                        .small()
                        .ghost()
                        .child(dialog_close_icon(14., cx))
                        .accessibility_label(tr(language, TextKey::Close))
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                ),
        )
}

fn input_can_submit(input: &Entity<InputState>, window: &mut Window, cx: &mut App) -> bool {
    input.read(cx).focus_handle(cx).is_focused(window)
        && !edit_input_is_composing(input, window, cx)
}

pub(super) fn edit_input_is_composing(
    input: &Entity<InputState>,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    input.read(cx).focus_handle(cx).is_focused(window)
        && input.update(cx, |input, cx| {
            gpui_kit::EntityInputHandler::marked_text_range(input, window, cx).is_some()
        })
}

fn edit_dialog_actions() -> Div {
    crate::gpui_port::components::dialog_actions()
        .key_context(EDIT_DIALOG_BUTTONS)
        .flex_wrap()
        .mt_0()
}

fn cancel_edit_dialog(language: UiLanguage, width: f32, cx: &App) -> AnyElement {
    dialog_action_button(
        "cancel",
        width,
        tr(language, TextKey::Cancel),
        false,
        crate::gpui_port::components::DialogActionVariant::Secondary,
        cx,
        |_, window, cx| window.close_dialog(cx),
    )
}

fn dialog_hint(language: UiLanguage, key: TextKey, cx: &App) -> Div {
    div()
        .text_size(px(11.5))
        .text_color(crate::gpui_port::theme::color(
            cx,
            crate::gpui_port::theme::UiColor::MutedForeground,
        ))
        .child(tr(language, key))
}

impl RenameWindow {
    pub(super) fn on_input(
        &mut self,
        _: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::PressEnter {
                secondary: false,
                shift: false,
            } if input_can_submit(&self.input, window, cx) => {
                self.commit(window, cx);
            }
            InputEvent::Change if self.invalid_stem => {
                self.invalid_stem = false;
                cx.notify();
            }
            _ => {}
        }
    }

    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.input.read(cx).value();
        let stem = value.trim();
        if !crate::infra::fs::valid_rename_stem(&self.target_path, stem) {
            self.show_invalid_stem(window, cx);
            return;
        }
        let Some(parent) = self.parent.upgrade() else {
            return;
        };
        let close = parent.update(cx, |parent, cx| {
            let source_is_current = matches!(
                parent.model.entry_for_selection(&self.target_book_id),
                Some(LibraryEntry::Archive(book))
                    if book.id == self.target_book_id
                        && book.path.as_ref() == self.target_path
                        && SourceRevision::from_file_state(book.size, Some(book.modified))
                            == self.target_revision
            );
            if !source_is_current
                || !rename_file_identity(&self.target_path).is_ok_and(|(identity, revision)| {
                    identity == self.physical_target && revision == self.target_revision
                })
            {
                parent.status = "Rename target changed; select the file again".into();
                cx.notify();
                return true;
            }
            match crate::infra::fs::rename_path_with_stem(&self.target_path, stem) {
                Ok(Some(new_path)) => parent.after_rename(&self.target_path, &new_path, cx),
                Ok(None) => {}
                Err(error) if error.kind() == std::io::ErrorKind::InvalidInput => return false,
                Err(error) => {
                    parent.status = format!("Rename failed: {error:#}");
                    cx.notify();
                }
            }
            true
        });
        if close {
            window.close_dialog(cx);
        } else {
            self.show_invalid_stem(window, cx);
        }
    }

    fn show_invalid_stem(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.invalid_stem = true;
        let focus = self.input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();
    }
}

impl Render for RenameWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(dialog_hint(self.language, TextKey::NewFileNamePrompt, cx))
            .child(Input::new(&self.input).h(px(32.)))
            .when(self.invalid_stem, |body| {
                body.child(dialog_hint(self.language, TextKey::InvalidFileName, cx))
            })
    }
}

impl RenameWindow {
    pub(super) fn footer(dialog: &Entity<Self>, cx: &App) -> impl IntoElement {
        let language = dialog.read(cx).language;
        let dialog = dialog.clone();
        edit_dialog_actions()
            .child(dialog_action_button(
                "rename-confirm",
                132.,
                tr(language, TextKey::Confirm),
                true,
                crate::gpui_port::components::DialogActionVariant::Primary,
                cx,
                move |_, window, cx| dialog.update(cx, |this, cx| this.commit(window, cx)),
            ))
            .child(cancel_edit_dialog(language, 132., cx))
    }
}

pub(super) struct GroupDialogWindow {
    pub(super) parent: WeakEntity<LibraryWindow>,
    pub(super) paths: Vec<PathBuf>,
    pub(super) targets: String,
    pub(super) input: Entity<InputState>,
    pub(super) _input_subscription: Subscription,
    pub(super) language: UiLanguage,
}

impl GroupDialogWindow {
    pub(super) fn on_input(
        &mut self,
        _: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => cx.notify(),
            InputEvent::PressEnter {
                secondary: false,
                shift: false,
            } if input_can_submit(&self.input, window, cx) => {
                self.confirm(window, cx);
            }
            _ => {}
        }
    }

    fn confirm(&self, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.input.read(cx).value();
        let group = value.trim();
        if !group.is_empty() {
            self.assign(Some(group), window, cx);
        }
    }

    fn assign(&self, group: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(parent) = self.parent.upgrade() {
            parent.update(cx, |parent, cx| {
                parent.assign_group_paths(&self.paths, group, cx)
            });
        }
        window.close_dialog(cx);
    }
}

impl Render for GroupDialogWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let language = self.language;
        let mut groups = self.parent.upgrade().map_or_else(Vec::new, |parent| {
            let model = &parent.read(cx).model;
            model
                .groups
                .groups
                .keys()
                .cloned()
                .chain(model.direct_group_names().map(str::to_owned))
                .collect::<Vec<_>>()
        });
        groups.sort();
        groups.dedup();
        let current_group = self.input.read(cx).value();
        let group_buttons = groups.iter().cloned().enumerate().map(|(index, group)| {
            let value = group.clone();
            let selected = current_group == group;
            crate::gpui_port::components::selected_button(
                Button::new(("existing-group", index))
                    .text()
                    .min_h(px(18.))
                    .px(px(3.))
                    .items_center()
                    .rounded(px(4.))
                    .border_1()
                    .border_color(crate::gpui_port::theme::color(
                        cx,
                        crate::gpui_port::theme::UiColor::Border,
                    ))
                    .custom(
                        ButtonCustomVariant::new(cx)
                            .color(crate::gpui_port::theme::color(
                                cx,
                                crate::gpui_port::theme::UiColor::Surface,
                            ))
                            .foreground(crate::gpui_port::theme::color(
                                cx,
                                crate::gpui_port::theme::UiColor::Foreground,
                            ))
                            .hover(crate::gpui_port::theme::color(
                                cx,
                                crate::gpui_port::theme::UiColor::Hover,
                            ))
                            .active(crate::gpui_port::theme::color(
                                cx,
                                crate::gpui_port::theme::UiColor::Hover,
                            )),
                    )
                    .max_w_full()
                    .focus_ring(true)
                    .child(div().text_size(px(13.)).line_clamp(1).child(group))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.input
                            .update(cx, |state, cx| state.set_value(value.clone(), window, cx));
                        cx.notify();
                    })),
                selected,
                false,
                cx,
            )
        });
        let border = crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Border);
        div()
            .flex()
            .flex_col()
            .gap_y(px(3.))
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(crate::gpui_port::theme::color(
                        cx,
                        crate::gpui_port::theme::UiColor::MutedForeground,
                    ))
                    .child(self.targets.clone()),
            )
            .child(div().w_full().h(px(1.)).bg(border))
            .when(!groups.is_empty(), |body| {
                body.child(dialog_hint(language, TextKey::ExistingGroups, cx))
                    .child(
                        div()
                            .key_context(EDIT_DIALOG_BUTTONS)
                            .flex()
                            .flex_wrap()
                            .gap_x(px(8.))
                            .gap_y(px(3.))
                            .children(group_buttons),
                    )
                    .child(div().w_full().h(px(1.)).bg(border))
            })
    }
}

impl GroupDialogWindow {
    pub(super) fn footer(dialog: &Entity<Self>, cx: &App) -> impl IntoElement {
        let language = dialog.read(cx).language;
        let input = dialog.read(cx).input.clone();
        let confirm = dialog.clone();
        let clear = dialog.clone();
        div()
            .flex()
            .flex_col()
            .gap_y(px(3.))
            .child(dialog_hint(language, TextKey::OrManualInput, cx))
            .child(Input::new(&input).w_full().h(px(22.)))
            .child(
                edit_dialog_actions()
                    .mt(px(5.))
                    .child(dialog_action_button(
                        "group-confirm",
                        100.,
                        tr(language, TextKey::Confirm),
                        true,
                        crate::gpui_port::components::DialogActionVariant::Primary,
                        cx,
                        move |_, window, cx| {
                            confirm.update(cx, |this, cx| this.confirm(window, cx))
                        },
                    ))
                    .child(dialog_action_button(
                        "group-clear",
                        120.,
                        tr(language, TextKey::ReturnToUncategorized),
                        false,
                        crate::gpui_port::components::DialogActionVariant::Secondary,
                        cx,
                        move |_, window, cx| {
                            clear.update(cx, |this, cx| this.assign(None, window, cx))
                        },
                    ))
                    .child(cancel_edit_dialog(language, 100., cx)),
            )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct LibraryPathIdentity(u64, u64);

impl LibraryPathIdentity {
    pub(super) fn is_available(self) -> bool {
        self.1 != 0
    }
}

pub(super) fn rename_file_identity(
    path: &Path,
) -> std::io::Result<(LibraryPathIdentity, SourceRevision)> {
    let (identity, metadata) = library_path_identity(path, false)?;
    Ok((
        identity,
        SourceRevision::from_file_state(metadata.len(), metadata.modified().ok()),
    ))
}

pub(super) fn library_path_identity(
    path: &Path,
    directory: bool,
) -> std::io::Result<(LibraryPathIdentity, std::fs::Metadata)> {
    #[cfg(windows)]
    let (identity, metadata) = {
        use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
        use windows::Win32::{
            Foundation::HANDLE,
            Storage::FileSystem::{
                BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO,
                FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FileAttributeTagInfo,
                GetFileInformationByHandle, GetFileInformationByHandleEx,
            },
        };

        // Inspect the final entry itself, including when it is a directory.
        let mut flags = FILE_FLAG_OPEN_REPARSE_POINT;
        if directory {
            flags |= FILE_FLAG_BACKUP_SEMANTICS;
        }
        let file = std::fs::OpenOptions::new()
            .access_mode(0)
            .custom_flags(flags.0)
            .open(path)?;
        let handle = HANDLE(file.as_raw_handle());
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // The file keeps the Windows handle valid for both queries.
        unsafe { GetFileInformationByHandle(handle, &mut info) }?;
        if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            let mut tag_info = FILE_ATTRIBUTE_TAG_INFO::default();
            // The output pointer and size describe a writable FILE_ATTRIBUTE_TAG_INFO.
            unsafe {
                GetFileInformationByHandleEx(
                    handle,
                    FileAttributeTagInfo,
                    (&mut tag_info as *mut FILE_ATTRIBUTE_TAG_INFO).cast(),
                    std::mem::size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
                )
            }?;
            // IsReparseTagNameSurrogate checks this bit, including for symlinks.
            const NAME_SURROGATE_BIT: u32 = 0x2000_0000;
            if tag_info.ReparseTag & NAME_SURROGATE_BIT != 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "found a name-surrogate reparse point",
                ));
            }
        }
        let file_index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
        (
            LibraryPathIdentity(u64::from(info.dwVolumeSerialNumber), file_index),
            file.metadata()?,
        )
    };
    #[cfg(unix)]
    let (identity, metadata) = {
        use std::os::unix::fs::MetadataExt;
        let metadata = std::fs::symlink_metadata(path)?;
        (
            LibraryPathIdentity(metadata.dev(), metadata.ino()),
            metadata,
        )
    };
    if metadata.file_type().is_symlink()
        || !(if directory {
            metadata.is_dir()
        } else {
            metadata.is_file()
        })
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "the source type does not match the library entry",
        ));
    }
    Ok((identity, metadata))
}

pub(super) fn format_entry_kind(path: &Path) -> String {
    let ext = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_uppercase);
    match ext.as_deref() {
        Some("JPG") | Some("JPEG") => "JPEG".into(),
        Some("PNG") => "PNG".into(),
        Some("WEBP") => "WebP".into(),
        Some("AVIF") => "AVIF".into(),
        Some("BMP") => "BMP".into(),
        Some("TIF") | Some("TIFF") => "TIFF".into(),
        Some("GIF") => "GIF".into(),
        Some(other) => other.to_owned(),
        None if path.is_dir() => "DIR".into(),
        None => "FILE".into(),
    }
}
