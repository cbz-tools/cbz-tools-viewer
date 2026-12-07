use super::*;
impl LibraryWindow {
    pub(super) fn dispatch_shortcut(
        &mut self,
        shortcut: &LibraryShortcut,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        #[cfg(windows)]
        if !crate::platform::windows_window::is_foreground_window(window) {
            cx.stop_propagation();
            return;
        }
        if self.has_modal_input_blocker() || window.has_active_dialog(cx) {
            cx.propagate();
            return;
        }
        if self.inline_rename.is_some() {
            cx.stop_propagation();
            return;
        }
        let path_input_focused = self
            .directory_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);
        if path_input_focused || self.path_editing {
            return;
        }
        if window
            .focused(cx)
            .is_some_and(|_| !self.focus.contains_focused(window, cx))
        {
            return;
        }

        let search_focused = self.search.read(cx).focus_handle(cx).is_focused(window);
        if shortcut.kind == LibraryShortcutKind::BeginPathEdit {
            self.begin_path_edit(window, cx);
            cx.stop_propagation();
            return;
        }
        if search_focused
            || window
                .focused(cx)
                .is_some_and(|_| !self.focus.contains_focused(window, cx))
        {
            return;
        }

        match shortcut.kind {
            LibraryShortcutKind::BeginPathEdit => unreachable!(),
            LibraryShortcutKind::FocusSearch => {
                let handle = self.search.read(cx).focus_handle(cx);
                window.focus(&handle, cx);
            }
            LibraryShortcutKind::SelectAll => {
                self.model.select_all_visible();
                self.sync_selected_path();
                cx.notify();
            }
            LibraryShortcutKind::Rename => {
                if self.app_settings.library_view_mode == LibraryViewMode::Details {
                    let selected_id = match self.model.selected.len() {
                        0 => self.model.primary.clone(),
                        1 => self.model.selected.iter().next().cloned().filter(|id| {
                            self.model.primary.as_ref().is_none_or(|primary| {
                                primary == id
                                    || self.model.visible_index_for_selection(primary).is_none()
                            })
                        }),
                        _ => None,
                    };
                    let target = selected_id.and_then(|id| {
                        let at = self.model.visible_index_for_selection(&id)?;
                        match self.model.visible_entry(at)? {
                            LibraryEntry::Archive(book) if book.id == id => Some(book.id.clone()),
                            _ => None,
                        }
                    });
                    if let Some(id) = target {
                        let visible_revision = self.model.visible_revision();
                        self.begin_inline_rename_for_id(&id, visible_revision, window, cx);
                    }
                } else if self.primary_is_archive() {
                    let visible_index = self
                        .model
                        .primary
                        .as_ref()
                        .and_then(|primary| self.model.visible_index_for_selection(primary));
                    if let Some(visible_index) = visible_index {
                        self.open_rename(visible_index, window, cx);
                    }
                }
            }
            LibraryShortcutKind::Delete => {
                if self.model.primary.is_some() {
                    self.delete_selected(window, cx);
                }
            }
            LibraryShortcutKind::NavigateBack => self.navigate_backward(cx),
            LibraryShortcutKind::NavigateForward => self.navigate_forward(cx),
            LibraryShortcutKind::NavigateParent => self.navigate_parent(cx),
            LibraryShortcutKind::OpenProperties => {
                if let Some(entry) = self
                    .model
                    .primary
                    .as_ref()
                    .and_then(|primary| {
                        self.model
                            .visible_index_for_selection(primary)
                            .and_then(|at| self.model.visible_entry(at))
                    })
                    .cloned()
                {
                    self.open_properties(&entry, window, cx);
                }
            }
            LibraryShortcutKind::Reload => self.reload_library_and_tree(cx),
            LibraryShortcutKind::OpenSelected => {
                let selected = self
                    .model
                    .primary
                    .as_ref()
                    .and_then(|primary| {
                        self.model
                            .visible_index_for_selection(primary)
                            .and_then(|at| self.model.visible_entry(at))
                    })
                    .cloned();
                if let Some(entry) = selected {
                    self.start_book(entry, cx);
                }
            }
            LibraryShortcutKind::MoveGrid { direction, extend } => {
                self.move_grid_selection(direction, extend, window, cx);
            }
        }
        cx.stop_propagation();
    }

    pub(super) fn move_grid_selection(
        &mut self,
        direction: GridSelectionDirection,
        extend: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.app_settings.library_view_mode == LibraryViewMode::Details
            && matches!(
                direction,
                GridSelectionDirection::Left | GridSelectionDirection::Right
            )
        {
            return;
        }

        let current = self
            .model
            .primary
            .as_ref()
            .and_then(|primary| self.model.visible_index_for_selection(primary));
        let visible_count = self.model.visible_count();
        if visible_count == 0 {
            return;
        }
        let details_view = self.app_settings.library_view_mode == LibraryViewMode::Details;
        let next = library_grid_selection_target(
            if details_view { 1 } else { self.columns },
            if details_view {
                library_details_geometry(0.0).thumb_height
            } else {
                self.app_settings.thumb_h()
            },
            self.grid_scroll.bounds().size.height / px(1.),
            direction,
            current,
            visible_count,
        )
        .expect("a non-empty grid has a selection target");
        self.select_at_and_reveal(next, extend, window, cx);
        cx.notify();
    }

    pub(super) fn keyboard(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        #[cfg(windows)]
        if !crate::platform::windows_window::is_foreground_window(window) {
            cx.stop_propagation();
            return;
        }
        if self.has_modal_input_blocker() || window.has_active_dialog(cx) {
            return;
        }
        if let Some(edit) = self.inline_rename.as_ref() {
            if !edit.input.read(cx).focus_handle(cx).is_focused(window) {
                self.cancel_inline_rename(window, cx, false);
            }
            return;
        }
        let path_input_focused = self
            .directory_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);
        if path_input_focused {
            if event.keystroke.key.eq_ignore_ascii_case("escape") {
                self.cancel_path_edit(window, cx);
            }
            return;
        }
        if window
            .focused(cx)
            .is_some_and(|_| !self.focus.contains_focused(window, cx))
        {
            return;
        }
        let key = event.keystroke.key.to_ascii_lowercase();
        let ctrl = event.keystroke.modifiers.control;
        let shift = event.keystroke.modifiers.shift;
        let alt = event.keystroke.modifiers.alt;
        if self.path_editing {
            return;
        }
        if self.search.read(cx).focus_handle(cx).is_focused(window) {
            return;
        }
        // Dynamic tool keys use the raw bubble path only. Fixed Library
        // Actions and the confirmation capture retain their own handling.
        if !event.keystroke.modifiers.modified()
            && self.focus.contains_focused(window, cx)
            && let Some(index) = enabled_external_tool_indices(&self.app_settings)
                .into_iter()
                .find(|&index| {
                    key.eq_ignore_ascii_case(
                        &self.app_settings.external_tools[index]
                            .shortcut
                            .as_char()
                            .to_string(),
                    )
                })
        {
            cx.stop_propagation();
            if !event.is_held && self.external_tool_running.is_none() {
                self.run_external_tool_for_selection(index, cx);
            }
            return;
        }
        if ctrl && !shift && !alt && key == "c" {
            if crate::gpui_port::components::copy_text_selection(window, cx) {
                return;
            }
            if !event.is_held && self.primary_is_archive() {
                self.copy_selected(cx);
            }
        }
    }
}
