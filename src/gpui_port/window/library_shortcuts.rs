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
                if self.primary_is_archive() {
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
        let current = self
            .model
            .primary
            .as_ref()
            .and_then(|primary| self.model.visible_index_for_selection(primary));
        let visible_count = self.model.visible_count();
        if visible_count == 0 {
            return;
        }
        let last = visible_count - 1;
        let columns = self.columns.max(1);
        let current_index = current.unwrap_or(0).min(last);
        let row_start = current_index / columns * columns;
        let row_end = row_start
            .saturating_add(columns.saturating_sub(1))
            .min(last);
        let current_column = current_index % columns;
        let final_row_start = last / columns * columns;
        let next = match direction {
            GridSelectionDirection::Up => current.map_or(0, |index| index.saturating_sub(columns)),
            GridSelectionDirection::Down => current.map_or(columns.min(last), |index| {
                index.saturating_add(columns).min(last)
            }),
            GridSelectionDirection::Left => current.map_or(0, |index| index.saturating_sub(1)),
            GridSelectionDirection::Right => {
                current.map_or(1.min(last), |index| index.saturating_add(1).min(last))
            }
            GridSelectionDirection::RowStart => row_start,
            GridSelectionDirection::RowEnd => row_end,
            GridSelectionDirection::ColumnStart => current_column,
            GridSelectionDirection::ColumnEnd => {
                final_row_start.saturating_add(current_column).min(last)
            }
            GridSelectionDirection::ListStart => 0,
            GridSelectionDirection::ListEnd => last,
            GridSelectionDirection::PageUp | GridSelectionDirection::PageDown => {
                let row_height = library_grid_row_pitch(self.app_settings.thumb_h());
                let visible_rows = library_grid_page_rows(
                    self.grid_scroll.bounds().size.height / px(1.),
                    row_height,
                );
                let step = columns.saturating_mul(visible_rows).max(1);
                match direction {
                    GridSelectionDirection::PageUp => current_index.saturating_sub(step),
                    GridSelectionDirection::PageDown => {
                        current_index.saturating_add(step).min(last)
                    }
                    _ => unreachable!(),
                }
            }
        };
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
