use super::*;
impl LibraryWindow {
    pub(super) fn thumb_display_width_after_delta(&self, delta: i8) -> u16 {
        let before = self.app_settings.clamped_display_w();
        i32::from(before)
            .saturating_add(i32::from(delta).saturating_mul(i32::from(THUMB_DISPLAY_STEP)))
            .clamp(i32::from(THUMB_DISPLAY_MIN), i32::from(THUMB_DISPLAY_MAX)) as u16
    }

    pub(super) fn set_thumb_size_delta(&mut self, delta: i8, cx: &mut Context<Self>) -> bool {
        if delta == 0 {
            return false;
        }
        let before = self.app_settings.clamped_display_w();
        self.app_settings.thumb_display_w = self.thumb_display_width_after_delta(delta);
        if self.app_settings.thumb_display_w != before {
            self.scroll_primary_into_view_pending = true;
            if let Err(error) = self.app_settings.save_with_resources(&self.resources) {
                self.status = format!("Failed to save settings: {error}");
            }
            cx.notify();
            true
        } else {
            false
        }
    }

    pub(super) fn set_scope(&mut self, scope: LibraryScope, cx: &mut Context<Self>) {
        let changed = self.model.scope != scope;
        self.model.set_scope(scope);
        if changed {
            if let Some(context) = self.preview.pointer_context.clone() {
                self.refresh_hover_preview_after_scan(context.screen_x, context.screen_y, cx);
            } else if self.preview.target.is_some() || self.preview.hovered.is_some() {
                self.stop_preview(cx);
            }
        }
        cx.notify();
    }

    pub(super) fn reverse_sort(&mut self, cx: &mut Context<Self>) {
        let order = if self.model.sort_order == crate::domain::sort::SortOrder::Asc {
            crate::domain::sort::SortOrder::Desc
        } else {
            crate::domain::sort::SortOrder::Asc
        };
        self.model.set_sort(self.model.sort_key.clone(), order);
        if let Some(context) = self.preview.pointer_context.clone() {
            self.refresh_hover_preview_after_scan(context.screen_x, context.screen_y, cx);
        } else if self.preview.target.is_some() || self.preview.hovered.is_some() {
            self.stop_preview(cx);
        }
        cx.notify();
    }

    pub(super) fn open_history_path(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !path.exists() {
            return;
        }
        let target_path = crate::util::path_eq::normalize_path_for_selection(&path);
        let mut raw_matches = self.model.entries.iter().filter(|entry| {
            entry.thumb_id().is_some()
                && crate::util::path_eq::normalize_path_for_selection(entry.path()) == target_path
        });
        let Some(entry) = raw_matches.next().cloned() else {
            return;
        };
        if raw_matches.next().is_some() || !entry.path().exists() {
            return;
        }
        self.search
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.model.clear_filter_and_scope();
        let mut visible_matches = self.model.visible.iter().enumerate().filter(|(_, index)| {
            let entry = &self.model.entries[**index];
            entry.thumb_id().is_some()
                && crate::util::path_eq::normalize_path_for_selection(entry.path()) == target_path
        });
        let Some((at, _)) = visible_matches.next() else {
            return;
        };
        if visible_matches.next().is_some() {
            return;
        }
        self.select_at_and_reveal(at, false, window, cx);
        self.start_history_book(entry, cx);
        cx.notify();
    }

    pub(super) fn open_favorite_in_explorer(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.launch_shell_action(
            file_actions::ShellAction::Explorer,
            path.to_path_buf(),
            "Explorer",
            cx,
        );
    }
}
