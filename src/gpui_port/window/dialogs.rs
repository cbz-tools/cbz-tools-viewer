use super::*;
#[derive(Clone)]
pub(super) struct PropertyRow {
    pub(super) label: String,
    pub(super) value: String,
    pub(super) copy_value: bool,
    pub(super) height_lines: usize,
}

pub(super) const PROPERTY_LABEL_WIDTH: f32 = 72.;
pub(super) const PROPERTY_VALUE_WIDTH: f32 = 280.;
pub(super) const PROPERTY_TEXT_WIDTH: f32 = 244.;
pub(super) const PROPERTY_ACTION_WIDTH: f32 = 74.;
pub(super) const PROPERTY_CELL_GAP: f32 = 8.;
pub(super) const PROPERTY_LINE_HEIGHT: f32 = 18.;
pub(super) const PROPERTY_TEXT_FONT_SIZE: f32 = 12.;

pub(super) struct PropertiesWindow {
    pub(super) parent: Entity<LibraryWindow>,
    pub(super) rows: Vec<PropertyRow>,
    pub(super) language: UiLanguage,
    pub(super) focus: FocusHandle,
    pub(super) title_close_focus: FocusHandle,
    pub(super) close_focus: FocusHandle,
}

impl PropertiesWindow {
    fn close(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.parent.update(cx, |parent, cx| {
            parent.properties_dialog = None;
            window.focus(&parent.focus, cx);
            cx.notify();
        });
    }
}

impl Render for PropertiesWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.rows.clone();
        let language = self.language;
        let mut content = div()
            .w(px(PROPERTY_LABEL_WIDTH
                + PROPERTY_VALUE_WIDTH
                + PROPERTY_ACTION_WIDTH
                + 2. * PROPERTY_CELL_GAP))
            .flex()
            .flex_col()
            .gap(px(2.));
        for (index, row) in rows.into_iter().enumerate() {
            let row_height = PROPERTY_LINE_HEIGHT * row.height_lines as f32;
            let mut row_view = div()
                .w_full()
                .h(px(row_height))
                .flex()
                .items_start()
                .gap(px(PROPERTY_CELL_GAP))
                .child(
                    div()
                        .w(px(PROPERTY_LABEL_WIDTH))
                        .h(px(row_height))
                        .text_color(crate::gpui_port::theme::color(
                            cx,
                            crate::gpui_port::theme::UiColor::Foreground,
                        ))
                        .child(row.label),
                )
                .child(
                    div()
                        .w(px(PROPERTY_VALUE_WIDTH))
                        .h(px(row_height))
                        .text_color(crate::gpui_port::theme::color(
                            cx,
                            crate::gpui_port::theme::UiColor::Foreground,
                        ))
                        .child(
                            div()
                                .w(px(PROPERTY_TEXT_WIDTH))
                                .h(px(row_height))
                                .whitespace_normal()
                                .line_clamp(row.height_lines)
                                .text_ellipsis()
                                .text_size(px(PROPERTY_TEXT_FONT_SIZE))
                                .line_height(px(PROPERTY_LINE_HEIGHT))
                                .child(row.value.clone()),
                        ),
                );
            if row.copy_value {
                let copy = row.value;
                row_view = row_view.child(
                    Button::new(("copy-property", index))
                        .w(px(PROPERTY_ACTION_WIDTH))
                        .h(px(PROPERTY_LINE_HEIGHT))
                        .label(tr(language, TextKey::Copy))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                        })),
                );
            } else {
                row_view = row_view.child(div().w(px(PROPERTY_ACTION_WIDTH)).h(px(row_height)));
            }
            content = content.child(row_view);
        }
        content = content.child(
            crate::gpui_port::components::dialog_actions()
                .group("properties-actions")
                .child(
                    crate::gpui_port::components::dialog_action_button_with_focus(
                        "properties-close",
                        132.,
                        tr(language, TextKey::Close),
                        true,
                        crate::gpui_port::components::DialogActionVariant::Primary,
                        false,
                        Some(&self.close_focus),
                        cx,
                        cx.listener(|this, _, window, cx| this.close(window, cx)),
                    ),
                ),
        );
        let close_button = crate::gpui_port::components::icon_button(
            Button::new("properties-title-close")
                .accessibility_label(tr(language, TextKey::Close))
                .track_focus(&self.title_close_focus)
                .child(dialog_close_icon(14., cx)),
            22.,
        );
        crate::gpui_port::components::modal_input_barrier(
            div()
                .id("properties-dialog-overlay")
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .right_0()
                .flex()
                .items_center()
                .justify_center()
                .track_focus(&self.focus)
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    match event.keystroke.key.to_ascii_lowercase().as_str() {
                        "escape" => this.close(window, cx),
                        "tab" => crate::gpui_port::components::cycle_dialog_focus_scope(
                            &this.focus,
                            event.keystroke.modifiers.shift,
                            window,
                            cx,
                        ),
                        _ => {}
                    }
                    cx.stop_propagation();
                }))
                .child(
                    crate::gpui_port::components::dialog_surface(500., cx)
                        .flex()
                        .flex_col()
                        .child(crate::gpui_port::components::dialog_header(
                            tr(language, TextKey::PropertiesTitle),
                            close_button.on_click(
                                cx.listener(|this, _, window, cx| this.close(window, cx)),
                            ),
                            cx,
                        ))
                        .child(
                            crate::gpui_port::components::dialog_body(cx)
                                .mt(px(8.))
                                .child(content),
                        ),
                ),
        )
    }
}

pub(super) struct GroupDialogWindow {
    pub(super) parent: Entity<LibraryWindow>,
    pub(super) indices: Vec<usize>,
    pub(super) input: Entity<InputState>,
    pub(super) _input_subscription: Subscription,
    pub(super) language: UiLanguage,
    pub(super) focus: FocusHandle,
}

pub(super) struct RenameWindow {
    pub(super) parent: Entity<LibraryWindow>,
    pub(super) target_path: PathBuf,
    pub(super) target_book_id: BookId,
    pub(super) target_revision: SourceRevision,
    pub(super) input: Entity<InputState>,
    pub(super) language: UiLanguage,
    pub(super) focus: FocusHandle,
}

impl RenameWindow {
    fn close(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.parent.update(cx, |parent, cx| {
            parent.rename_dialog = None;
            window.focus(&parent.focus, cx);
            cx.notify();
        });
    }

    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let stem = self.input.read(cx).value().to_string();
        let source_is_current = self
            .parent
            .read(cx)
            .model
            .entry_for_selection(&self.target_book_id)
            .is_some_and(|entry| {
                let LibraryEntry::Archive(book) = entry else {
                    return false;
                };
                crate::util::path_eq::paths_equivalent_for_selection(
                    book.path.as_ref(),
                    &self.target_path,
                ) && SourceRevision::from_file_state(book.size, Some(book.modified))
                    == self.target_revision
            });
        let filesystem_is_current = std::fs::metadata(&self.target_path).is_ok_and(|metadata| {
            SourceRevision::from_file_state(metadata.len(), metadata.modified().ok())
                == self.target_revision
        });
        if !source_is_current || !filesystem_is_current {
            self.parent.update(cx, |parent, cx| {
                parent.status = "Rename target changed; select the file again".into();
                cx.notify();
            });
            self.close(window, cx);
            return;
        }
        match crate::infra::fs::rename_path_with_stem(&self.target_path, &stem) {
            Ok(Some(new_path)) => {
                let path = self.target_path.clone();
                self.parent.update(cx, |parent, cx| {
                    parent.after_rename(&path, &new_path, cx);
                });
            }
            Ok(None) => {}
            Err(error) => {
                self.parent.update(cx, |parent, cx| {
                    parent.status = format!("Rename failed: {error:#}");
                    cx.notify();
                });
            }
        }
        self.close(window, cx);
    }
}

impl Render for RenameWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let language = self.language;
        let close_button = crate::gpui_port::components::icon_button(
            Button::new("rename-title-close")
                .accessibility_label(tr(language, TextKey::Close))
                .child(dialog_close_icon(14., cx)),
            22.,
        );
        crate::gpui_port::components::modal_input_barrier(
            div()
                .id("rename-dialog-overlay")
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .right_0()
                .flex()
                .items_center()
                .justify_center()
                .track_focus(&self.focus)
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    match event.keystroke.key.to_ascii_lowercase().as_str() {
                        "escape" => this.close(window, cx),
                        "tab" => crate::gpui_port::components::cycle_dialog_focus_scope(
                            &this.focus,
                            event.keystroke.modifiers.shift,
                            window,
                            cx,
                        ),
                        "enter" if this.input.read(cx).focus_handle(cx).is_focused(window) => {
                            this.commit(window, cx)
                        }
                        _ => return,
                    }
                    cx.stop_propagation();
                }))
                .child(
                    crate::gpui_port::components::dialog_surface(520., cx)
                        .flex()
                        .flex_col()
                        .child(crate::gpui_port::components::dialog_header(
                            tr(language, TextKey::RenameTitle),
                            close_button.on_click(
                                cx.listener(|this, _, window, cx| this.close(window, cx)),
                            ),
                            cx,
                        ))
                        .child(
                            crate::gpui_port::components::dialog_body(cx)
                                .mt(px(8.))
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(crate::gpui_port::theme::color(
                                            cx,
                                            crate::gpui_port::theme::UiColor::MutedForeground,
                                        ))
                                        .child(tr(language, TextKey::NewFileNamePrompt)),
                                )
                                .child(div().mt(px(8.)).child(Input::new(&self.input).h(px(32.))))
                                .child(
                                    crate::gpui_port::components::dialog_actions()
                                        .mt(px(14.))
                                        .group("rename-actions")
                                        .child(dialog_action_button(
                                            "rename-confirm",
                                            132.,
                                            tr(language, TextKey::Confirm),
                                            true,
                                            crate::gpui_port::components::DialogActionVariant::Primary,
                                            cx,
                                            cx.listener(|this, _, window, cx| {
                                                this.commit(window, cx)
                                            }),
                                        ))
                                        .child(dialog_action_button(
                                            "rename-cancel",
                                            132.,
                                            tr(language, TextKey::Cancel),
                                            false,
                                            crate::gpui_port::components::DialogActionVariant::Secondary,
                                            cx,
                                            cx.listener(|this, _, window, cx| {
                                                this.close(window, cx)
                                            }),
                                        )),
                                ),
                        ),
                ),
        )
    }
}

impl GroupDialogWindow {
    fn close(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.parent.update(cx, |parent, cx| {
            parent.group_dialog = None;
            window.focus(&parent.focus, cx);
            cx.notify();
        });
    }

    fn assign(&mut self, group: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let indices = self.indices.clone();
        let group_for_parent = group.clone();
        self.parent.update(cx, move |parent, cx| {
            parent.assign_group_indices(&indices, group_for_parent.as_deref(), cx);
            parent.group_dialog = None;
            window.focus(&parent.focus, cx);
            cx.notify();
        });
    }
}

impl Render for GroupDialogWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let language = self.language;
        let (groups, targets) = {
            let parent = self.parent.read(cx);
            let mut groups = parent
                .model
                .groups
                .groups
                .keys()
                .cloned()
                .collect::<Vec<_>>();
            groups.extend(parent.model.direct_group_names().map(str::to_owned));
            groups.sort();
            groups.dedup();
            let targets = if self.indices.len() == 1 {
                self.indices
                    .first()
                    .and_then(|&index| parent.model.visible_entry(index))
                    .and_then(|entry| match entry {
                        LibraryEntry::Archive(metadata) => Some(metadata.title.to_string()),
                        _ => None,
                    })
                    .unwrap_or_default()
            } else {
                tr(language, TextKey::GroupTargetsSentence).replacen(
                    "{}",
                    &self.indices.len().to_string(),
                    1,
                )
            };
            (groups, targets)
        };
        let current_group = self.input.read(cx).value().to_string();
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
        let close_button = crate::gpui_port::components::icon_button(
            Button::new("group-title-close")
                .accessibility_label(tr(language, TextKey::Close))
                .child(dialog_close_icon(14., cx)),
            22.,
        );
        crate::gpui_port::components::modal_input_barrier(
            div()
                .id("group-dialog-overlay")
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .right_0()
                .flex()
                .items_center()
                .justify_center()
                .track_focus(&self.focus)
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    match event.keystroke.key.to_ascii_lowercase().as_str() {
                        "escape" => this.close(window, cx),
                        "tab" => crate::gpui_port::components::cycle_dialog_focus_scope(
                            &this.focus,
                            event.keystroke.modifiers.shift,
                            window,
                            cx,
                        ),
                        "enter" => {
                            let input_focused =
                                this.input.read(cx).focus_handle(cx).is_focused(window);
                            if input_focused {
                                let group = this.input.read(cx).value().trim().to_owned();
                                if !group.is_empty() {
                                    this.assign(Some(group), window, cx);
                                }
                            }
                        }
                        _ => return,
                    }
                    cx.stop_propagation();
                }))
                .child(
                    crate::gpui_port::components::dialog_surface(464., cx)
                        .flex()
                        .flex_col()
                        .child(crate::gpui_port::components::dialog_header(
                            tr(language, TextKey::GroupSettingsTitle),
                            close_button.on_click(
                                cx.listener(|this, _, window, cx| this.close(window, cx)),
                            ),
                            cx,
                        ))
                        .child(
                            crate::gpui_port::components::dialog_body(cx)
                                .mt(px(8.))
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
                                        .child(targets),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .h(px(1.))
                                        .bg(crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Border)),
                                )
                                .children((!groups.is_empty()).then(|| {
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
                                                .child(tr(language, TextKey::ExistingGroups)),
                                        )
                                        .child(
                                            div()
                                                .max_h(px(PROPERTY_LINE_HEIGHT * 20.))
                                                .overflow_y_scrollbar()
                                                .flex()
                                                .flex_wrap()
                                                .gap_x(px(8.))
                                                .gap_y(px(3.))
                                                .children(group_buttons),
                                        )
                                        .child(div().w_full().h(px(1.)).bg(crate::gpui_port::theme::color(
                                            cx,
                                            crate::gpui_port::theme::UiColor::Border,
                                        )))
                                        .into_any_element()
                                }))
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(crate::gpui_port::theme::color(
                                            cx,
                                            crate::gpui_port::theme::UiColor::MutedForeground,
                                        ))
                                        .child(tr(language, TextKey::OrManualInput)),
                                )
                                .child(Input::new(&self.input).w_full().h(px(22.)))
                                .child(
                                    div()
                                        .w_full()
                                        .h(px(1.))
                                        .bg(crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Border)),
                                )
                                .child(
                                    crate::gpui_port::components::dialog_actions()
                                        .mt(px(8.))
                                        .group("group-actions")
                                        .child(dialog_action_button(
                                            "group-confirm",
                                            100.,
                                            tr(language, TextKey::Confirm),
                                            true,
                                            crate::gpui_port::components::DialogActionVariant::Primary,
                                            cx,
                                            cx.listener(|this, _, window, cx| {
                                                let group =
                                                    this.input.read(cx).value().trim().to_owned();
                                                if !group.is_empty() {
                                                    this.assign(Some(group), window, cx);
                                                }
                                            }),
                                        ))
                                        .child(dialog_action_button(
                                            "group-clear",
                                            120.,
                                            tr(language, TextKey::ReturnToUncategorized),
                                            false,
                                            crate::gpui_port::components::DialogActionVariant::Secondary,
                                            cx,
                                            cx.listener(|this, _, window, cx| {
                                                this.assign(None, window, cx)
                                            }),
                                        ))
                                        .child(dialog_action_button(
                                            "group-cancel",
                                            100.,
                                            tr(language, TextKey::Cancel),
                                            false,
                                            crate::gpui_port::components::DialogActionVariant::Secondary,
                                            cx,
                                            cx.listener(|this, _, window, cx| {
                                                this.close(window, cx)
                                            }),
                                        )),
                                ),
                        ),
                ),
        )
    }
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
