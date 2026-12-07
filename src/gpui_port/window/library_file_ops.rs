use super::*;
use gpui_kit::component::dialog::DialogEntrance;

impl LibraryWindow {
    pub(super) fn selected_paths(&self) -> Vec<PathBuf> {
        self.paths_at_visible_indices(&self.model.effective_selection())
    }

    pub(super) fn paths_at_visible_indices(&self, indices: &[usize]) -> Vec<PathBuf> {
        indices
            .iter()
            .filter_map(|&at| self.model.visible_entry(at))
            .map(|entry| entry.path().to_path_buf())
            .collect()
    }

    pub(super) fn archive_paths_at_visible_indices(&self, indices: &[usize]) -> Vec<PathBuf> {
        indices
            .iter()
            .filter_map(|&at| self.model.visible_entry(at))
            .filter(|entry| matches!(entry, LibraryEntry::Archive(_)))
            .map(|entry| entry.path().to_path_buf())
            .collect()
    }

    pub(super) fn sync_selected_path(&mut self) {
        self.model.session.selected_path = self
            .model
            .primary
            .as_ref()
            .and_then(|id| self.model.entry_for_selection(id))
            .filter(|entry| matches!(entry, LibraryEntry::Archive(_)))
            .map(|entry| entry.path().to_string_lossy().into_owned());
    }

    pub(super) fn select_at(&mut self, visible_at: usize, extend: bool, toggle: bool) {
        self.model.select_at(visible_at, extend, toggle);
        self.sync_selected_path();
    }

    pub(super) fn visible_grid_index_for_id(
        &self,
        id: &BookId,
        visible_revision: u64,
    ) -> Option<usize> {
        if self.model.visible_revision() != visible_revision {
            return None;
        }
        let at = self.model.visible_index_for_selection(id)?;
        self.model
            .visible_entry(at)
            .filter(|entry| LibraryModel::selection_id(entry).as_ref() == Some(id))
            .map(|_| at)
    }

    pub(super) fn select_at_and_reveal(
        &mut self,
        visible_at: usize,
        extend: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.select_at(visible_at, extend, false);
        let scroll_changed = self.scroll_visible_index_into_view(visible_at, window);
        if scroll_changed {
            if let Some((x, y)) = self
                .preview
                .pointer_context
                .as_ref()
                .map(|context| (context.screen_x, context.screen_y))
            {
                self.refresh_hover_preview_at_pointer(x, y, cx);
            } else if self.preview.target.is_some() || self.preview.hovered.is_some() {
                self.stop_preview(cx);
            }
        }
    }

    pub(super) fn scroll_visible_index_into_view(
        &mut self,
        visible_at: usize,
        _window: &Window,
    ) -> bool {
        if self.app_settings.library_view_mode == LibraryViewMode::Details {
            library_details_reveal_index(&self.grid_scroll, visible_at)
        } else {
            library_grid_reveal_index(
                &self.grid_scroll,
                visible_at,
                self.columns,
                self.app_settings.thumb_h(),
            )
        }
    }

    pub(super) fn reorder_favorite_directory_paths(
        &mut self,
        source: &Path,
        destination: &Path,
        after: bool,
        cx: &mut Context<Self>,
    ) {
        let favorites = &self.model.session.favorite_dirs;
        let position = |candidate: &String| {
            crate::util::path_eq::paths_equivalent_for_selection(Path::new(candidate), source)
        };
        let Some(source_index) = favorites.iter().position(position) else {
            return;
        };
        let Some(destination_index) = favorites.iter().position(|candidate| {
            crate::util::path_eq::paths_equivalent_for_selection(Path::new(candidate), destination)
        }) else {
            return;
        };
        if source_index == destination_index {
            return;
        }
        let mut next = favorites.clone();
        let path = next.remove(source_index);
        let destination_index = next
            .iter()
            .position(|candidate| {
                crate::util::path_eq::paths_equivalent_for_selection(
                    Path::new(candidate),
                    destination,
                )
            })
            .expect("destination remains after removing a different source");
        let insert_at = destination_index + usize::from(after);
        next.insert(insert_at, path);
        if next == self.model.session.favorite_dirs {
            return;
        }
        self.model.session.favorite_dirs = next;
        self.model.session.save_library_fields();
        cx.notify();
    }

    pub(super) fn selected_archive_paths(&mut self) -> Arc<Vec<PathBuf>> {
        let key = SelectedArchivePathsCacheKey {
            entries_revision: self.model.entries_revision(),
            visible_revision: self.model.visible_revision(),
            selection_revision: self.model.selection_revision(),
        };
        if let Some((cached_key, paths)) = &self.selected_archive_paths_cache
            && *cached_key == key
        {
            return Arc::clone(paths);
        }
        let paths =
            Arc::new(self.archive_paths_at_visible_indices(&self.model.effective_selection()));
        self.selected_archive_paths_cache = Some((key, Arc::clone(&paths)));
        paths
    }

    pub(super) fn primary_is_archive(&self) -> bool {
        self.model
            .primary
            .as_ref()
            .and_then(|primary| self.model.entry_for_selection(primary))
            .is_some_and(|entry| matches!(entry, LibraryEntry::Archive(_)))
    }

    pub(super) fn after_file_operation(
        &mut self,
        result: anyhow::Result<String>,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(message) => {
                self.status = message;
                let root = self.model.root.clone();
                self.scan(root, cx);
            }
            Err(error) => {
                self.status = format!("File operation failed: {error:#}");
                let root = self.model.root.clone();
                self.scan(root, cx);
                cx.notify();
            }
        }
    }

    pub(super) fn after_rename(
        &mut self,
        old_path: &Path,
        new_path: &Path,
        cx: &mut Context<Self>,
    ) {
        let old_normalized = crate::util::path_eq::normalize_path_for_selection(old_path);
        let new_normalized = crate::util::path_eq::normalize_path_for_selection(new_path);
        if let Some(LibraryEntry::Archive(book)) = self
            .model
            .entries
            .iter()
            .find(|entry| matches!(entry, LibraryEntry::Archive(_)) && entry.path() == old_path)
            .cloned()
        {
            let new_id = BookId::from_path(new_path);
            self.thumb_worker.remove_book_cache(book.id.clone());
            self.page_map_failure_cache.remove(&book.id);
            self.page_map_failure_cache.remove(&new_id);
            self.page_map_failure_revision = self.page_map_failure_revision.wrapping_add(1);
            {
                let _artifact_guard = self.artifact_gate.write();
                let modified = Some(book.modified);
                crate::infra::cache::rename_disk_thumb_artifact(
                    &book.id, &new_id, book.size, modified,
                );
                crate::infra::cache::rename_disk_page_map_artifact(
                    &book.id, &new_id, book.size, modified,
                );
                crate::infra::cache::rename_artifact_failure(
                    &book.id, &new_id, book.size, modified,
                );
                crate::infra::cache::remove_disk_thumbs_by_id(&book.id);
                crate::infra::cache::remove_disk_page_maps_by_id(&book.id);
                crate::infra::cache::remove_artifact_failures_by_id(&book.id);
            }
            self.remove_cached_thumbnail(&book.id, cx);
            self.thumbnail_store.clear_ready(&book.id);
            self.thumbnail_store.clear_loading(&book.id);
        }

        let mut history_changed = false;
        for entry in &mut self.model.session.history {
            let entry_normalized = if entry.normalized_path.is_empty() {
                crate::util::path_eq::normalize_path_for_selection(&entry.path)
            } else {
                entry.normalized_path.clone()
            };
            if entry_normalized == old_normalized {
                entry.path = new_path.to_path_buf();
                entry.normalized_path = new_normalized.clone();
                history_changed = true;
            }
        }
        if history_changed {
            self.model.touch_history_revision();
        }
        self.reload_added_history_if_changed(cx);
        let added_history_changed =
            self.added_history_store
                .update_path(&old_normalized, Some(new_path), false);
        self.invalidate_added_history_cache();
        if added_history_changed {
            self.schedule_added_history_save(cx);
        }

        let retired_history_thumbnails = self
            .thumbnail_store
            .rekey_history_path_state(&old_normalized, &new_normalized);
        for image in retired_history_thumbnails {
            self.retire_thumbnail_image(image, cx);
        }
        if let Some(path) = self.pending_navigation_selection.as_mut()
            && crate::util::path_eq::paths_equivalent_for_selection(path, old_path)
        {
            *path = new_path.to_path_buf();
        }
        if let Some((_, restore)) = self.pending_scan_restore.as_mut()
            && restore.selected_path.as_ref().is_some_and(|path| {
                crate::util::path_eq::paths_equivalent_for_selection(path, old_path)
            })
        {
            restore.selected_path = Some(new_path.to_path_buf());
        }
        if let Some(path) = self.pending_drop_select.as_mut()
            && crate::util::path_eq::paths_equivalent_for_selection(path, old_path)
        {
            *path = new_path.to_path_buf();
        }
        if let Some((_, path)) = self.pending_path_input_selection.as_mut()
            && crate::util::path_eq::paths_equivalent_for_selection(path, old_path)
        {
            *path = new_path.to_path_buf();
        }
        for path in &mut self.model.previous_navigation_books {
            if crate::util::path_eq::paths_equivalent_for_selection(path, old_path) {
                *path = new_path.to_path_buf();
            }
        }

        SettingsStore::rename_path_on_disk(old_path, new_path);
        self.model.rename_book_settings(old_path, new_path);
        if self.model.favorites.rename_path(old_path, new_path) && !self.model.favorites.save() {
            tracing::warn!(
                old_path = %old_path.display(),
                new_path = %new_path.display(),
                "favorite rename save failed"
            );
            self.model.favorites = FavoriteStore::load();
        }
        self.model.publish_navigation_snapshot();
        match crate::infra::kind_group_store::rename_override(
            &old_path.to_string_lossy(),
            &new_path.to_string_lossy(),
        ) {
            Ok(true) => self.model.rename_group_override(old_path, new_path),
            Ok(false) => {}
            Err(error) => {
                tracing::debug!(
                    error = %error,
                    old_path = %old_path.display(),
                    new_path = %new_path.display(),
                    "kind-group override rename failed"
                );
                let _ = self.model.refresh_groups();
            }
        }
        self.model.session.selected_path = Some(new_path.to_string_lossy().into_owned());
        self.model.session.save_library_fields();

        self.model.clear_selection();
        let root = self.model.root.clone();
        self.scan(root, cx);
        self.pending_path_input_selection = Some((self.scan_generation, new_path.to_path_buf()));
    }

    pub(super) fn commit_archive_rename(
        &mut self,
        target: &RenameTarget,
        stem: &str,
        cx: &mut Context<Self>,
    ) -> RenameCommitOutcome {
        let stem = stem.trim();
        if !crate::infra::fs::valid_rename_stem(&target.path, stem) {
            return RenameCommitOutcome::InvalidName;
        }

        let source_is_current = matches!(
            self.model.entry_for_selection(&target.book_id),
            Some(LibraryEntry::Archive(book))
                if book.id == target.book_id
                    && book.path.as_ref() == target.path
                    && SourceRevision::from_file_state(book.size, Some(book.modified))
                        == target.revision
        );
        let visible_target_is_current = target.visible_revision.is_none_or(|visible_revision| {
            self.app_settings.library_view_mode == LibraryViewMode::Details
                && self
                    .visible_grid_index_for_id(&target.book_id, visible_revision)
                    .is_some()
        });
        if !source_is_current
            || !visible_target_is_current
            || !rename_file_identity(&target.path).is_ok_and(|(identity, revision)| {
                identity == target.physical_identity && revision == target.revision
            })
        {
            self.status = "Rename target changed; select the file again".into();
            cx.notify();
            return RenameCommitOutcome::TargetChanged;
        }

        match crate::infra::fs::rename_path_with_stem(&target.path, stem) {
            Ok(Some(new_path)) => {
                self.after_rename(&target.path, &new_path, cx);
                RenameCommitOutcome::Completed
            }
            Ok(None) => RenameCommitOutcome::Completed,
            Err(error) if error.kind() == std::io::ErrorKind::InvalidInput => {
                RenameCommitOutcome::InvalidName
            }
            Err(error) => {
                self.status = format!("Rename failed: {error:#}");
                cx.notify();
                RenameCommitOutcome::Failed
            }
        }
    }

    pub(super) fn migrate_book_path_after_rebuild(
        &mut self,
        old_path: &Path,
        new_path: &Path,
        cx: &mut Context<Self>,
    ) {
        let old_normalized = crate::util::path_eq::normalize_path_for_selection(old_path);
        let new_normalized = crate::util::path_eq::normalize_path_for_selection(new_path);
        if old_normalized == new_normalized {
            self.clear_history_thumbnail_state_for_path(new_path, cx);
            return;
        }

        let mut history_changed = false;
        for entry in &mut self.model.session.history {
            let entry_normalized = if entry.normalized_path.is_empty() {
                crate::util::path_eq::normalize_path_for_selection(&entry.path)
            } else {
                entry.normalized_path.clone()
            };
            if entry_normalized == old_normalized {
                entry.path = new_path.to_path_buf();
                entry.normalized_path = new_normalized.clone();
                history_changed = true;
            }
        }
        if history_changed {
            self.model.touch_history_revision();
        }
        self.reload_added_history_if_changed(cx);
        let added_history_changed =
            self.added_history_store
                .update_path(&old_normalized, Some(new_path), false);
        self.invalidate_added_history_cache();
        if added_history_changed {
            self.schedule_added_history_save(cx);
        }
        self.clear_history_thumbnail_state_for_path(old_path, cx);
        self.clear_history_thumbnail_state_for_path(new_path, cx);

        for path in self
            .pending_navigation_selection
            .iter_mut()
            .chain(
                self.pending_scan_restore
                    .iter_mut()
                    .filter_map(|(_, restore)| restore.selected_path.as_mut()),
            )
            .chain(self.pending_drop_select.iter_mut())
            .chain(
                self.pending_path_input_selection
                    .iter_mut()
                    .map(|(_, path)| path),
            )
        {
            if crate::util::path_eq::paths_equivalent_for_selection(path, old_path) {
                *path = new_path.to_path_buf();
            }
        }
        for path in &mut self.model.previous_navigation_books {
            if crate::util::path_eq::paths_equivalent_for_selection(path, old_path) {
                *path = new_path.to_path_buf();
            }
        }

        if self.model.favorites.rename_path(old_path, new_path) && !self.model.favorites.save() {
            tracing::warn!(
                old_path = %old_path.display(),
                new_path = %new_path.display(),
                "favorite rebuild migration save failed"
            );
            self.model.favorites = FavoriteStore::load();
        }
        self.model.publish_navigation_snapshot();
        match crate::infra::kind_group_store::rename_override(
            &old_path.to_string_lossy(),
            &new_path.to_string_lossy(),
        ) {
            Ok(true) => self.model.rename_group_override(old_path, new_path),
            Ok(false) => {}
            Err(error) => {
                tracing::debug!(
                    error = %error,
                    old_path = %old_path.display(),
                    new_path = %new_path.display(),
                    "kind-group rebuild migration failed"
                );
                let _ = self.model.refresh_groups();
            }
        }
        self.model.session.selected_path = Some(new_path.to_string_lossy().into_owned());
        self.model.session.save_library_fields();
    }

    pub(super) fn clear_deleted_thumbnail_state(&mut self, id: &BookId, cx: &mut Context<Self>) {
        self.page_map_failure_cache.remove(id);
        self.page_map_failure_revision = self.page_map_failure_revision.wrapping_add(1);
        self.remove_cached_thumbnail(id, cx);
        self.thumbnail_store.clear_ready(id);
        self.thumbnail_store.clear_loading(id);
        self.set_thumbnail_failure(id, false);
        self.thumbnail_store.set_force_reload(id.clone(), false);
        self.thumbnail_store.clear_video_request(id);
        self.thumbnail_store.remove_display_demand_for(id);
        if self.thumbnail_store.remove_prefetch_artifact(id) {
            self.thumb_worker
                .set_prefetch_artifact_ids(self.thumbnail_store.clone_prefetch_artifact_ids());
        }
        if self.thumbnail_store.remove_visible_artifact(id) {
            self.thumb_worker
                .set_visible_artifact_ids(self.thumbnail_store.clone_visible_artifact_ids());
        }
    }

    pub(super) fn clear_history_thumbnail_state_for_path(
        &mut self,
        path: &Path,
        cx: &mut Context<Self>,
    ) {
        let normalized = crate::util::path_eq::normalize_path_for_selection(path);
        self.retain_history_thumbnail_images(
            |key| history_thumbnail_key_path(key).is_none_or(|key_path| key_path != normalized),
            cx,
        );
        self.thumbnail_store.retain_history_load_state(|key| {
            history_thumbnail_key_path(key).is_none_or(|key_path| key_path != normalized)
        });
        self.thumbnail_store
            .bump_history_path_generation(&normalized);
    }

    pub(super) fn purge_deleted_book_settings(&mut self, paths: &[PathBuf]) -> anyhow::Result<()> {
        for path in paths {
            self.model.remove_book_settings_at_exact_path(path);
        }
        if !paths.is_empty() {
            SettingsStore::purge_removed_paths_from_disk(paths.iter().map(PathBuf::as_path))?;
        }
        Ok(())
    }

    pub(super) fn cleanup_deleted_path(
        &mut self,
        path: &Path,
        was_directory: bool,
        update_added_history: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let normalized = crate::util::path_eq::normalize_path_for_selection(path);
        let root_normalized = crate::util::path_eq::normalize_path_for_selection(&self.model.root);
        let clears_current_directory = !self.model.root.as_os_str().is_empty()
            && crate::util::path_eq::normalized_path_is_same_or_descendant(
                &root_normalized,
                &normalized,
            );
        let pending_path_matches = |candidate: &Path| {
            crate::util::path_eq::normalize_path_for_selection(candidate) == normalized
        };
        if self
            .pending_navigation_selection
            .as_ref()
            .is_some_and(|candidate| pending_path_matches(candidate))
        {
            self.pending_navigation_selection = None;
        }
        if self
            .pending_drop_select
            .as_ref()
            .is_some_and(|candidate| pending_path_matches(candidate))
        {
            self.pending_drop_select = None;
        }
        if let Some((_, restore)) = self.pending_scan_restore.as_mut()
            && restore
                .selected_path
                .as_ref()
                .is_some_and(|candidate| pending_path_matches(candidate))
        {
            restore.selected_path = None;
        }
        if self
            .pending_path_input_selection
            .as_ref()
            .is_some_and(|(_, candidate)| pending_path_matches(candidate))
        {
            self.pending_path_input_selection = None;
        }
        let entry = self
            .model
            .entries
            .iter()
            .find(|entry| crate::util::path_eq::paths_equivalent_for_selection(entry.path(), path))
            .cloned();
        let remove_descendants = was_directory
            || matches!(
                entry.as_ref(),
                Some(LibraryEntry::Folder(_) | LibraryEntry::FolderBook(_))
            );
        let background_job_id_for_entry = |entry: &LibraryEntry| match entry {
            LibraryEntry::VideoFile(video) => Some((video.id.clone(), true)),
            _ => entry.thumb_id().map(|id| (id, false)),
        };
        let exact_background_job_id = entry.as_ref().and_then(background_job_id_for_entry);
        let mut removed_background_jobs = Vec::new();
        let mut seen_background_job_ids = std::collections::HashSet::new();
        if remove_descendants {
            for removed_entry in self.model.entries.iter().filter(|entry| {
                let entry_path = crate::util::path_eq::normalize_path_for_selection(entry.path());
                crate::util::path_eq::normalized_path_is_same_or_descendant(
                    &entry_path,
                    &normalized,
                )
            }) {
                if let Some((id, is_video)) = background_job_id_for_entry(removed_entry)
                    && seen_background_job_ids.insert(id.clone())
                {
                    removed_background_jobs.push((id, is_video));
                }
            }
        } else if let Some((id, is_video)) = exact_background_job_id.as_ref() {
            removed_background_jobs.push((id.clone(), *is_video));
        }
        if let Some(entry) = entry.as_ref() {
            if let Some(id) = entry.thumb_id() {
                self.thumb_worker.remove_book_cache(id.clone());
                self.clear_deleted_thumbnail_state(&id, cx);
                if self.preview.target.as_ref() == Some(&id) {
                    self.stop_preview(cx);
                }
                let _artifact_guard = self.artifact_gate.write();
                if let LibraryEntry::Archive(book) = entry {
                    let key = (book.id.clone(), book.size, Some(book.modified));
                    crate::infra::cache::remove_disk_thumb_by_key(&key);
                    crate::infra::cache::remove_disk_page_map_by_key(&key);
                    crate::infra::cache::remove_artifact_failure_by_key(&key);
                } else {
                    crate::infra::cache::remove_disk_thumbs_by_id(&id);
                    crate::infra::cache::remove_disk_page_maps_by_id(&id);
                    crate::infra::cache::remove_artifact_failures_by_id(&id);
                }
            } else if let LibraryEntry::VideoFile(video) = entry {
                self.thumb_worker.remove_video_cache(video.id.clone());
                self.clear_deleted_thumbnail_state(&video.id, cx);
                let _artifact_guard = self.artifact_gate.write();
                crate::infra::cache::remove_disk_thumbs_by_id(&video.id);
                crate::infra::cache::remove_artifact_failures_by_id(&video.id);
            }
        }

        for (id, is_video) in removed_background_jobs {
            if exact_background_job_id
                .as_ref()
                .is_none_or(|(exact_id, _)| exact_id != &id)
            {
                if is_video {
                    self.thumb_worker.remove_video_cache(id.clone());
                } else {
                    self.thumb_worker.remove_book_cache(id.clone());
                }
                self.clear_deleted_thumbnail_state(&id, cx);
            }
            self.cancel_background_thumbnail_job_for(&id);
        }

        if remove_descendants {
            let removed_book_ids = self
                .model
                .entries
                .iter()
                .filter(|entry| {
                    let entry_path =
                        crate::util::path_eq::normalize_path_for_selection(entry.path());
                    crate::util::path_eq::normalized_path_is_same_or_descendant(
                        &entry_path,
                        &normalized,
                    )
                })
                .filter_map(|entry| match entry {
                    LibraryEntry::Archive(book) => Some(book.id.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            for book_id in removed_book_ids {
                self.page_map_failure_cache.remove(&book_id);
            }
            self.page_map_failure_revision = self.page_map_failure_revision.wrapping_add(1);
        } else {
            self.page_map_failure_cache.remove(&BookId::from_path(path));
            self.page_map_failure_revision = self.page_map_failure_revision.wrapping_add(1);
        }
        let removed_favorite = self.model.favorites.remove(path);
        if removed_favorite && !self.model.favorites.save() {
            log::warn!(
                "[favorite] save failed after delete; reloading favorites store path={}",
                path.display()
            );
            self.model.favorites = FavoriteStore::load();
        }
        let removed_entries = if remove_descendants {
            self.model.remove_entries_under_paths(&[path.to_path_buf()])
        } else {
            self.model.remove_entries_by_paths(&[path.to_path_buf()])
        };
        if removed_favorite && !removed_entries {
            self.model.publish_navigation_snapshot();
        }
        for history in &mut self.model.session.history {
            if history.normalized_path.is_empty() {
                history.normalized_path =
                    crate::util::path_eq::normalize_path_for_selection(&history.path);
            }
        }
        let old_history_len = self.model.session.history.len();
        self.model.session.history.retain(|history| {
            if remove_descendants {
                !crate::util::path_eq::normalized_path_is_same_or_descendant(
                    &history.normalized_path,
                    &normalized,
                )
            } else {
                history.normalized_path != normalized
            }
        });
        if self.model.session.history.len() != old_history_len {
            self.model.touch_history_revision();
        }
        if update_added_history {
            self.reload_added_history_if_changed(cx);
            let added_history_changed = self
                .added_history_store
                .remove_paths([(normalized.clone(), remove_descendants)]);
            self.invalidate_added_history_cache();
            if added_history_changed {
                self.schedule_added_history_save(cx);
            }
        }
        match crate::infra::kind_group_store::remove_overrides_bulk(&[path
            .to_string_lossy()
            .into_owned()])
        {
            Ok(()) => self.model.remove_group_override(path),
            Err(error) => {
                tracing::debug!(
                    error = %error,
                    path = %path.display(),
                    "kind-group override remove skipped"
                );
                let _ = self.model.refresh_groups();
            }
        }
        self.retain_history_thumbnail_images(
            |key| {
                history_thumbnail_key_path(key).is_none_or(|path| {
                    !if remove_descendants {
                        crate::util::path_eq::normalized_path_is_same_or_descendant(
                            &path,
                            &normalized,
                        )
                    } else {
                        path == normalized
                    }
                })
            },
            cx,
        );
        self.thumbnail_store.retain_history_load_state(|key| {
            history_thumbnail_key_path(key).is_none_or(|path| {
                !if remove_descendants {
                    crate::util::path_eq::normalized_path_is_same_or_descendant(&path, &normalized)
                } else {
                    path == normalized
                }
            })
        });
        self.thumbnail_store
            .bump_history_generations_matching(|path| {
                if remove_descendants {
                    crate::util::path_eq::normalized_path_is_same_or_descendant(path, &normalized)
                } else {
                    path == normalized
                }
            });
        if let Some(id) = entry.as_ref().and_then(LibraryEntry::thumb_id) {
            self.model.remove_from_selection(&id);
        }
        if clears_current_directory {
            self.scan_generation = self.scan_generation.saturating_add(1);
            self.async_load_generation = self.async_load_generation.saturating_add(1);
            self.async_load_running = false;
            self.invalidate_diff_scan();
            self.pending_scan_restore = None;
            self.pending_manual_reload_restore = None;
            self.pending_source_changed_refresh = None;
            self.pending_navigation_selection = None;
            self.pending_drop_select = None;
            self.pending_path_input_selection = None;
            self.stop_preview(cx);
            self.thumbnail_store.clear_display_demand();
            self.thumbnail_store.clear_visible_artifacts();
            self.thumbnail_store.clear_prefetch_artifacts();
            self.thumb_worker.set_visible_artifact_ids(HashSet::new());
            self.thumb_worker.set_prefetch_artifact_ids(HashSet::new());
            self.thumbnail_store.clear_transient_thumbnail_requests();
            self.clear_thumbnails(cx);
            self.clear_failed_thumbnails();
            self.thumbnail_store.clear_force_reload_requests();
            self.thumb_worker.clear_pending_tasks();
            self.cancel_background_thumbnail_job_preparation();
            self.model.begin_directory_load(PathBuf::new());
            self.model.session.last_dir = None;
            self.model.session.selected_path = None;
            self.directory_watcher.set_path(None);
            self.tree.reload_current(None);
            self.path_editing = false;
            self.clear_path_input_pending = true;
            self.last_synced_directory.clear();
        } else if remove_descendants {
            self.tree.reload_current(Some(&self.model.root));
        }
        remove_descendants
    }

    pub(super) fn begin_inline_rename_for_id(
        &mut self,
        id: &BookId,
        visible_revision: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.app_settings.library_view_mode != LibraryViewMode::Details
            || self.has_modal_input_blocker()
            || window.has_active_dialog(cx)
        {
            return;
        }
        let Some(at) = self.visible_grid_index_for_id(id, visible_revision) else {
            return;
        };
        let Some(LibraryEntry::Archive(book)) = self.model.visible_entry(at) else {
            return;
        };
        let path = book.path.to_path_buf();
        let book_id = book.id.clone();
        let target_revision = SourceRevision::from_file_state(book.size, Some(book.modified));
        let Ok((physical_identity, revision)) = rename_file_identity(&path) else {
            self.status = "Rename target changed; select the file again".into();
            cx.notify();
            return;
        };
        if revision != target_revision {
            self.status = "Rename target changed; select the file again".into();
            cx.notify();
            return;
        }

        self.scroll_visible_index_into_view(at, window);
        self.cancel_inline_rename(window, cx, false);
        let language = self.app_settings.ui_language;
        let initial = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
        let cursor_position = initial.chars().count() as u32;
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(tr(language, TextKey::NewFileNameHint))
                .default_value(initial)
        });
        input.update(cx, |input, cx| {
            input.set_cursor_position(
                gpui_kit::component::input::Position::new(0, cursor_position),
                window,
                cx,
            );
        });
        let subscription = cx.subscribe_in(&input, window, Self::on_inline_rename_input);
        self.inline_rename_generation = self.inline_rename_generation.wrapping_add(1);
        self.inline_rename = Some(InlineRename {
            target: RenameTarget {
                path,
                book_id,
                revision,
                physical_identity,
                visible_revision: Some(visible_revision),
            },
            input: input.clone(),
            _subscription: subscription,
            generation: self.inline_rename_generation,
            invalid: false,
        });
        cx.notify();
        let focus = input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    }

    pub(super) fn inline_rename_is_current(&self) -> bool {
        let Some(edit) = self.inline_rename.as_ref() else {
            return true;
        };
        let target = &edit.target;
        let Some(visible_revision) = target.visible_revision else {
            return false;
        };
        self.app_settings.library_view_mode == LibraryViewMode::Details
            && self.model.visible_revision() == visible_revision
            && self
                .model
                .visible_index_for_selection(&target.book_id)
                .and_then(|at| self.model.visible_entry(at))
                .is_some_and(|entry| {
                    matches!(entry, LibraryEntry::Archive(book)
                        if book.id == target.book_id
                            && book.path.as_ref() == target.path
                            && SourceRevision::from_file_state(book.size, Some(book.modified))
                                == target.revision)
                })
    }

    pub(super) fn cancel_inline_rename(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        return_focus: bool,
    ) {
        let Some(edit) = self.inline_rename.take() else {
            return;
        };
        let restore_focus = return_focus && edit.input.read(cx).focus_handle(cx).is_focused(window);
        if restore_focus {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    fn on_inline_rename_input(
        &mut self,
        input: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .inline_rename
            .as_ref()
            .is_some_and(|edit| edit.input == *input)
        {
            return;
        }
        match event {
            InputEvent::PressEnter {
                secondary: false,
                shift: false,
            } if input.read(cx).focus_handle(cx).is_focused(window)
                && !edit_input_is_composing(input, window, cx) =>
            {
                self.commit_inline_rename(window, cx);
            }
            InputEvent::Change if self.inline_rename.as_ref().is_some_and(|edit| edit.invalid) => {
                if let Some(edit) = self.inline_rename.as_mut() {
                    edit.invalid = false;
                }
                cx.notify();
            }
            InputEvent::Blur => self.cancel_inline_rename(window, cx, false),
            _ => {}
        }
    }

    fn commit_inline_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.inline_rename.take() else {
            return;
        };
        let value = edit.input.read(cx).value();
        match self.commit_archive_rename(&edit.target, &value, cx) {
            RenameCommitOutcome::InvalidName => {
                self.status = tr(self.app_settings.ui_language, TextKey::InvalidFileName).into();
                self.inline_rename = Some(InlineRename {
                    invalid: true,
                    ..edit
                });
                cx.notify();
            }
            RenameCommitOutcome::TargetChanged | RenameCommitOutcome::Completed => {
                window.focus(&self.focus, cx);
                cx.notify();
            }
            RenameCommitOutcome::Failed => {
                self.inline_rename = Some(edit);
                cx.notify();
            }
        }
    }

    pub(super) fn rename_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let indices = self.model.effective_selection();
        if indices.len() != 1 {
            self.status = "Select exactly one item to rename".into();
            cx.notify();
            return;
        }
        let visible_index = indices[0];
        if !self
            .model
            .visible_entry(visible_index)
            .is_some_and(|entry| matches!(entry, LibraryEntry::Archive(_)))
        {
            self.status = "Only archive files can be renamed".into();
            cx.notify();
            return;
        }
        self.open_rename(visible_index, window, cx);
    }

    pub(super) fn open_rename(
        &mut self,
        visible_index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.has_modal_input_blocker() || window.has_active_dialog(cx) {
            return;
        }
        let Some((path, target_book_id, target_revision)) = self
            .model
            .visible_entry(visible_index)
            .and_then(|entry| match entry {
                LibraryEntry::Archive(book) => Some((
                    book.path.to_path_buf(),
                    book.id.clone(),
                    SourceRevision::from_file_state(book.size, Some(book.modified)),
                )),
                _ => None,
            })
        else {
            self.status = "Only archive files can be renamed".into();
            cx.notify();
            return;
        };
        let Ok((physical_target, revision)) = rename_file_identity(&path) else {
            self.status = "Rename target changed; select the file again".into();
            cx.notify();
            return;
        };
        if revision != target_revision {
            self.status = "Rename target changed; select the file again".into();
            cx.notify();
            return;
        }
        let language = self.app_settings.ui_language;
        let parent = cx.weak_entity();
        let library_focus = self.focus.clone();
        window.defer(cx, move |window, cx| {
            if window.has_active_dialog(cx) {
                return;
            }
            let initial = path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default();
            let cursor_position = initial.chars().count() as u32;
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(tr(language, TextKey::NewFileNameHint))
                    .default_value(initial)
            });
            input.update(cx, |input, cx| {
                input.set_cursor_position(
                    gpui_kit::component::input::Position::new(0, cursor_position),
                    window,
                    cx,
                );
            });
            let dialog = cx.new(|cx: &mut Context<RenameWindow>| RenameWindow {
                _input_subscription: cx.subscribe_in(&input, window, RenameWindow::on_input),
                parent,
                target_path: path,
                target_book_id,
                target_revision,
                physical_target,
                input: input.clone(),
                language,
                invalid_stem: false,
            });
            // The triggering menu has dismissed. Give Kit the Library's stable return focus.
            window.focus(&library_focus, cx);
            let dialog_input = input.clone();
            window.open_dialog(cx, move |shell, _, cx| {
                let cancel_input = dialog_input.clone();
                shell
                    .title(edit_dialog_title(language, TextKey::RenameTitle, cx))
                    .close_button(false)
                    .width(px(520.))
                    .centered()
                    .entrance(DialogEntrance::None)
                    .overlay(false)
                    .overlay_closable(false)
                    .on_ok(|_, _, _| false)
                    .on_cancel(move |_, window, cx| {
                        !edit_input_is_composing(&cancel_input, window, cx)
                    })
                    .child(dialog.clone())
                    .footer(RenameWindow::footer(&dialog, cx))
            });
            window.focus(&input.read(cx).focus_handle(cx), cx);
        });
    }

    pub(super) fn copy_selected(&mut self, cx: &mut Context<Self>) {
        let paths = self.selected_archive_paths();
        self.copy_paths(paths.as_ref(), cx);
    }

    pub(super) fn copy_paths(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        match file_actions::copy_to_clipboard(paths) {
            Ok(()) => self.status = format!("Copied {} file path(s)", paths.len()),
            Err(error) => self.status = format!("Copy failed: {error:#}"),
        }
        cx.notify();
    }

    pub(super) fn delete_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.begin_delete_indices(self.model.effective_selection(), window, cx);
    }

    pub(super) fn begin_delete_indices(
        &mut self,
        indices: Vec<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.has_modal_input_blocker() || window.has_active_dialog(cx) {
            return;
        }
        match self.capture_library_targets(indices, false) {
            Ok(targets) if !targets.is_empty() => {
                self.open_library_confirmation(LibraryConfirmation::Delete(targets), cx);
            }
            Ok(_) => {}
            Err(error) => self.report_confirmation_target_error(error, cx),
        }
    }

    fn capture_library_targets(
        &self,
        mut indices: Vec<usize>,
        books_only: bool,
    ) -> anyhow::Result<Vec<LibraryActionTarget>> {
        use anyhow::Context as _;

        indices.sort_unstable();
        indices.dedup();
        let mut targets = Vec::new();
        let mut paths = std::collections::HashSet::new();
        let mut ids = std::collections::HashSet::new();
        for index in indices {
            let entry = self
                .model
                .visible_entry(index)
                .context("Selection changed")?;
            if books_only && !entry.is_favorite_target() {
                continue;
            }
            let path = entry.path();
            if !paths.insert(path.as_os_str()) {
                continue;
            }
            let (kind, id, modified) = LibraryActionKind::from_entry(entry);
            anyhow::ensure!(ids.insert(id), "Conflicting book ID for {}", path.display());
            let (identity, metadata) = library_path_identity(path, kind.is_directory())
                .with_context(|| format!("Cannot inspect {}", path.display()))?;
            anyhow::ensure!(
                identity.is_available(),
                "No file identity for {}",
                path.display()
            );
            let actual_modified = metadata
                .modified()
                .with_context(|| format!("Cannot read modification time for {}", path.display()))?;
            anyhow::ensure!(
                modified == Some(actual_modified)
                    && (kind.is_directory() || metadata.len() == entry.size()),
                "Library entry changed: {}",
                path.display()
            );
            targets.push(LibraryActionTarget {
                id: id.clone(),
                path: path.to_path_buf(),
                title: entry.title().to_owned(),
                kind,
                size: entry.size(),
                modified: actual_modified,
                identity,
            });
        }
        Ok(targets)
    }

    fn verify_library_targets(
        &self,
        targets: &[LibraryActionTarget],
        deleting: bool,
    ) -> anyhow::Result<()> {
        use anyhow::Context as _;

        let entries: HashMap<_, _> = self
            .model
            .entries
            .iter()
            .map(|entry| (entry.path().as_os_str(), entry))
            .collect();
        // Delete's existing Library/history cleanup uses selection-normalized paths.
        // Reject ambiguous names before it can invalidate a different entry.
        if deleting {
            use crate::util::path_eq::normalize_path_for_selection;
            let mut selected_counts: HashMap<_, _> = targets
                .iter()
                .map(|target| (normalize_path_for_selection(&target.path), 0usize))
                .collect();
            for entry in &self.model.entries {
                if let Some(count) =
                    selected_counts.get_mut(&normalize_path_for_selection(entry.path()))
                {
                    *count += 1;
                }
            }
            anyhow::ensure!(
                selected_counts.values().all(|&count| count == 1),
                "A delete target has an ambiguous or missing Library path"
            );
        }
        for target in targets {
            let path = &target.path;
            let entry = entries
                .get(path.as_os_str())
                .with_context(|| format!("Library entry is missing: {}", path.display()))?;
            let (kind, id, modified) = LibraryActionKind::from_entry(entry);
            anyhow::ensure!(
                kind == target.kind
                    && id == &target.id
                    && modified == Some(target.modified)
                    && entry.size() == target.size,
                "Library entry changed: {}",
                path.display()
            );
            target
                .verify_source()
                .with_context(|| format!("Source changed: {}", path.display()))?;
        }
        Ok(())
    }

    fn report_confirmation_target_error(&mut self, error: anyhow::Error, cx: &mut Context<Self>) {
        self.status =
            format!("{error:#}. Refresh the Library if needed and reopen the confirmation.");
        cx.notify();
    }

    fn commit_delete_selected(
        &mut self,
        targets: &[LibraryActionTarget],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use anyhow::Context as _;

        let delete_guard = match crate::gpui_port::book_access::DeleteGuard::for_library(
            targets.iter().map(|target| {
                (
                    target.path.as_path(),
                    target.kind.is_directory(),
                    target.kind == LibraryActionKind::Image,
                )
            }),
        ) {
            Ok(guard) => guard,
            Err(error) => {
                let Some(target) = targets.first() else {
                    return;
                };
                self.status = error.feedback(self.app_settings.ui_language, &target.path);
                self.show_library_notification(self.status.clone(), None, window, cx);
                cx.notify();
                return;
            }
        };

        let mut remaining_visible_paths = self
            .model
            .visible
            .iter()
            .filter_map(|index| self.model.entries.get(*index))
            .map(|entry| entry.path().to_path_buf())
            .collect::<Vec<_>>();
        let mut primary_index = self.model.primary.as_ref().and_then(|primary| {
            self.model.visible.iter().position(|index| {
                self.model
                    .entries
                    .get(*index)
                    .and_then(LibraryModel::selection_id)
                    .as_ref()
                    == Some(primary)
            })
        });
        let mut anchor_index = self.model.anchor.as_ref().and_then(|anchor| {
            self.model.visible.iter().position(|index| {
                self.model
                    .entries
                    .get(*index)
                    .and_then(LibraryModel::selection_id)
                    .as_ref()
                    == Some(anchor)
            })
        });
        let mut deleted_paths = Vec::new();
        let mut deleted_history_paths = Vec::new();
        let mut error = None;
        let mut settings_cleanup_error = None;
        let mut removed_settings = Vec::new();
        let mut saved =
            crate::domain::archive_settings::SavedBookPaths::load(self.model.book_settings.paths());
        for target in targets {
            let path = &target.path;
            if target.kind == LibraryActionKind::Video {
                tracing::debug!(path = %path.display(), "video delete");
            }
            let was_directory = target.kind.is_directory();
            // Earlier deletes may have taken time. Recheck the entry before calling
            // the typed path-based operation, without reinterpreting a file as a directory.
            let mut settings = None;
            let result = target
                .verify_source()
                .with_context(|| {
                    format!(
                        "Source changed: {}. Reopen the confirmation",
                        path.display()
                    )
                })
                .and_then(|()| {
                    settings =
                        Some(saved.capture(path, was_directory, delete_guard.removal_key(path)));
                    if was_directory {
                        std::fs::remove_dir_all(path)
                    } else {
                        std::fs::remove_file(path)
                    }
                    .with_context(|| format!("Could not delete {}", path.display()))
                });
            if let Err(delete_error) = result {
                if let Some(settings) = settings.filter(|_| was_directory) {
                    let (paths, resolution) = settings.removed_paths(true, None);
                    removed_settings.extend(paths);
                    if let Err(error) = resolution {
                        tracing::warn!(%error, path = %path.display(), "partial delete settings cleanup failed");
                    }
                }
                tracing::error!(
                    "delete failed: {} kind={} — {delete_error}",
                    path.display(),
                    if was_directory { "folder" } else { "file" }
                );
                error = Some(delete_error);
                break;
            }
            tracing::info!(
                "deleted: {} kind={}",
                path.display(),
                if was_directory { "folder" } else { "file" }
            );
            let incarnation = delete_guard.record_removal(path);
            let resolution = settings.map_or(Ok(()), |settings| {
                let (paths, resolution) = settings.removed_paths(false, None);
                removed_settings.extend(paths);
                resolution
            });
            if let Err(error) = incarnation.map_err(anyhow::Error::from).and(resolution) {
                tracing::warn!(%error, path = %path.display(), "deleted book settings cleanup failed");
                settings_cleanup_error = Some(format!("{}: {error:#}", path.display()));
            }
            deleted_paths.push(path.clone());
            if let Some(deleted_index) = remaining_visible_paths.iter().position(|candidate| {
                crate::util::path_eq::paths_equivalent_for_selection(candidate, path)
            }) {
                remaining_visible_paths.remove(deleted_index);
                let new_last = remaining_visible_paths.len().saturating_sub(1);
                if let Some(index) = primary_index.as_mut() {
                    if *index > deleted_index {
                        *index -= 1;
                    } else if *index == deleted_index {
                        primary_index = (!remaining_visible_paths.is_empty())
                            .then_some(deleted_index.min(new_last));
                    }
                }
                if let Some(index) = anchor_index.as_mut() {
                    if *index > deleted_index {
                        *index -= 1;
                    } else if *index == deleted_index {
                        anchor_index = (!remaining_visible_paths.is_empty())
                            .then_some(deleted_index.min(new_last));
                    }
                }
            }
            let remove_descendants = self.cleanup_deleted_path(path, was_directory, false, cx);
            deleted_history_paths.push((
                crate::util::path_eq::normalize_path_for_selection(path),
                remove_descendants,
            ));
        }
        let purge = self.purge_deleted_book_settings(&removed_settings);
        if let Err(error) = saved.read_error.take().map_or(Ok(()), Err).and(purge) {
            tracing::warn!(%error, "deleted book settings cleanup failed");
            settings_cleanup_error = Some(format!("{error:#}"));
        }
        if !deleted_paths.is_empty() {
            self.reload_added_history_if_changed(cx);
            let added_history_changed =
                self.added_history_store.remove_paths(deleted_history_paths);
            self.invalidate_added_history_cache();
            if added_history_changed {
                self.schedule_added_history_save(cx);
            }
            if error.is_some() {
                tracing::error!(
                    "delete aborted: treated as whole-operation failure (already deleted entries remain)"
                );
            }
            let restored_primary = primary_index
                .and_then(|index| remaining_visible_paths.get(index))
                .and_then(|path| {
                    self.model.entries.iter().find(|entry| {
                        crate::util::path_eq::paths_equivalent_for_selection(entry.path(), path)
                    })
                })
                .and_then(LibraryModel::selection_id);
            let restored_anchor = anchor_index
                .and_then(|index| remaining_visible_paths.get(index))
                .and_then(|path| {
                    self.model.entries.iter().find(|entry| {
                        crate::util::path_eq::paths_equivalent_for_selection(entry.path(), path)
                    })
                })
                .and_then(LibraryModel::selection_id);
            if let Some(primary) = restored_primary {
                self.model.primary = Some(primary.clone());
                self.model.anchor = restored_anchor.or(Some(primary));
            } else if primary_index.is_some() {
                self.model.clear_selection();
            }
            self.model.mark_selection_changed();
            self.sync_selected_path();
            self.model.flush();
            if let Some(cleanup_error) = settings_cleanup_error {
                self.status = format!(
                    "Deleted {} item(s). Book settings cleanup failed: {cleanup_error}",
                    deleted_paths.len()
                );
                if let Some(error) = error {
                    self.status
                        .push_str(&format!("\nFurther deletion failed: {error:#}"));
                }
                self.show_library_notification(self.status.clone(), None, window, cx);
            } else if let Some(error) = error {
                self.status = format!(
                    "Deleted {} item(s). Further deletion failed: {error:#}",
                    deleted_paths.len()
                );
            } else {
                self.status = format!("Deleted {} item(s)", deleted_paths.len());
                self.show_library_notification(
                    self.status.clone(),
                    Some(Duration::from_secs(2)),
                    window,
                    cx,
                );
            }
            cx.notify();
        } else if let Some(error) = error {
            self.after_file_operation(Err(error), cx);
        } else {
            self.status = "Deleted 0 item(s)".into();
            cx.notify();
        }
    }

    pub(super) fn reveal_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.launch_shell_action(file_actions::ShellAction::Explorer, path, "Explorer", cx);
    }

    pub(super) fn reveal_selected(&mut self, cx: &mut Context<Self>) {
        let path = self.selected_paths().into_iter().next();
        if let Some(path) = path {
            self.reveal_path(path, cx);
        } else {
            self.status = "Select a book first".into();
            cx.notify();
        }
    }

    pub(super) fn begin_reset_book_settings(
        &mut self,
        indices: Vec<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.has_modal_input_blocker() || window.has_active_dialog(cx) {
            return;
        }
        match self.capture_library_targets(indices, true) {
            Ok(targets) if !targets.is_empty() => {
                self.open_library_confirmation(LibraryConfirmation::ResetBookSettings(targets), cx);
            }
            Ok(_) => {
                self.status = "Select one or more books first".into();
                cx.notify();
            }
            Err(error) => self.report_confirmation_target_error(error, cx),
        }
    }

    pub(super) fn confirm_library_action(
        &mut self,
        action: &LibraryConfirmation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            LibraryConfirmation::Delete(targets)
            | LibraryConfirmation::ResetBookSettings(targets) => {
                if let Err(error) = self.verify_library_targets(
                    targets,
                    matches!(action, LibraryConfirmation::Delete(_)),
                ) {
                    self.report_confirmation_target_error(error, cx);
                    return;
                }
            }
            LibraryConfirmation::UnregisterDirectory(_)
            | LibraryConfirmation::AddedHistorySaveFailed => {}
        }
        match action {
            LibraryConfirmation::Delete(targets) => {
                self.commit_delete_selected(targets, window, cx)
            }
            LibraryConfirmation::ResetBookSettings(targets) => {
                if let Err(error) = SettingsStore::remove_confirmed_paths_from_disk(
                    targets.iter().map(|target| target.path.as_path()),
                ) {
                    self.status = format!("Could not reset book settings: {error:#}");
                    cx.notify();
                    return;
                }
                for target in targets {
                    let id = &target.id;
                    self.remove_cached_thumbnail(id, cx);
                    self.thumbnail_store.clear_ready(id);
                    self.thumbnail_store.clear_loading(id);
                    self.set_thumbnail_failure(id, false);
                    self.model.remove_static_page_map_count(id);
                    if self.preview.target.as_ref() == Some(id) {
                        self.stop_preview(cx);
                    }
                    self.thumb_worker.remove_book_cache(id.clone());
                }
                {
                    let _artifact_guard = self.artifact_gate.write();
                    for target in targets {
                        let id = &target.id;
                        crate::infra::cache::remove_disk_thumbs_by_id(id);
                        crate::infra::cache::remove_disk_page_maps_by_id(id);
                        crate::infra::cache::remove_artifact_failures_by_id(id);
                    }
                }
                for target in targets {
                    let path = &target.path;
                    self.clear_history_thumbnail_state_for_path(path, cx);
                    self.model.remove_book_settings_at_exact_path(path);
                }
                self.model.rebuild_visible();
                for target in targets {
                    let id = &target.id;
                    self.update_background_thumbnail_job_for(id, cx);
                }
                self.status = format!("Reset settings of {} book(s)", targets.len());
                cx.notify();
            }
            LibraryConfirmation::UnregisterDirectory(path) => {
                if let Err(error) = self.model.unpin_directory(path) {
                    self.report_confirmation_target_error(error, cx);
                }
                cx.notify();
            }
            LibraryConfirmation::AddedHistorySaveFailed => {
                self.retry_added_history_save_and_close(window, cx);
            }
        }
    }

    pub(super) fn group_selected(&mut self, group: Option<&str>, cx: &mut Context<Self>) {
        let paths = self.selected_paths();
        self.assign_group_paths(&paths, group, cx);
    }

    pub(super) fn assign_group_paths(
        &mut self,
        paths: &[PathBuf],
        group: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        match self.model.assign_group(paths, group) {
            Ok(()) => self.status = format!("Updated group for {} item(s)", paths.len()),
            Err(error) => self.status = format!("Group: {error:#}"),
        }
        cx.notify();
    }

    pub(super) fn open_group_dialog(
        &mut self,
        _at: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.has_modal_input_blocker() || window.has_active_dialog(cx) {
            return;
        }
        let books = self
            .model
            .effective_selection()
            .into_iter()
            .filter_map(|index| match self.model.visible_entry(index) {
                Some(LibraryEntry::Archive(book)) => Some(book),
                _ => None,
            })
            .collect::<Vec<_>>();
        if books.is_empty() {
            self.status = "Select one or more archives first".into();
            cx.notify();
            return;
        }
        let language = self.app_settings.ui_language;
        let targets = if let [book] = books.as_slice() {
            book.title.to_string()
        } else {
            tr(language, TextKey::GroupTargetsSentence).replacen("{}", &books.len().to_string(), 1)
        };
        let paths = books.iter().map(|book| book.path.to_path_buf()).collect();
        let parent = cx.weak_entity();
        let library_focus = self.focus.clone();
        window.defer(cx, move |window, cx| {
            if window.has_active_dialog(cx) {
                return;
            }
            let input = cx.new(|cx| {
                InputState::new(window, cx).placeholder(tr(language, TextKey::GroupNameHint))
            });
            let dialog = cx.new(|cx: &mut Context<GroupDialogWindow>| GroupDialogWindow {
                _input_subscription: cx.subscribe_in(&input, window, GroupDialogWindow::on_input),
                parent,
                paths,
                targets,
                input: input.clone(),
                language,
            });
            // The triggering menu has dismissed. Give Kit the Library's stable return focus.
            window.focus(&library_focus, cx);
            let dialog_input = input.clone();
            window.open_dialog(cx, move |shell, _, cx| {
                let cancel_input = dialog_input.clone();
                shell
                    .title(edit_dialog_title(language, TextKey::GroupSettingsTitle, cx))
                    .close_button(false)
                    .width(px(464.))
                    .centered()
                    .entrance(DialogEntrance::None)
                    .overlay(false)
                    .overlay_closable(false)
                    .on_ok(|_, _, _| false)
                    .on_cancel(move |_, window, cx| {
                        !edit_input_is_composing(&cancel_input, window, cx)
                    })
                    .child(dialog.clone())
                    .footer(GroupDialogWindow::footer(&dialog, cx))
            });
            window.focus(&input.read(cx).focus_handle(cx), cx);
        });
    }

    pub(super) fn open_properties(
        &mut self,
        entry: &LibraryEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.has_modal_input_blocker() || window.has_active_dialog(cx) {
            return;
        }
        let language = self.app_settings.ui_language;
        let path = entry.path();
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let modified = entry
            .modified()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .and_then(|duration| {
                Local
                    .timestamp_opt(duration.as_secs() as i64, duration.subsec_nanos())
                    .single()
            })
            .map(|date| date.format("%Y/%m/%d %H:%M").to_string())
            .unwrap_or_else(|| "-".to_owned());
        let mut rows = vec![
            PropertyRow {
                label: tr(language, TextKey::NameLabel).into(),
                value: name,
                copy_value: true,
                height_lines: 3,
            },
            PropertyRow {
                label: tr(language, TextKey::PathLabel).into(),
                value: path.display().to_string(),
                copy_value: true,
                height_lines: 3,
            },
            PropertyRow {
                label: tr(language, TextKey::TypeLabel).into(),
                value: if matches!(entry, LibraryEntry::Folder(_) | LibraryEntry::FolderBook(_)) {
                    "DIR".into()
                } else {
                    format_entry_kind(path)
                },
                copy_value: false,
                height_lines: 1,
            },
        ];
        if matches!(
            entry,
            LibraryEntry::Archive(_) | LibraryEntry::ImageFile(_) | LibraryEntry::VideoFile(_)
        ) {
            rows.push(PropertyRow {
                label: tr(language, TextKey::SizeLabel).into(),
                value: format_property_file_size(entry.size()),
                copy_value: false,
                height_lines: 1,
            });
        }
        rows.push(PropertyRow {
            label: tr(language, TextKey::ModifiedAt).into(),
            value: modified,
            copy_value: false,
            height_lines: 1,
        });
        if let Some(count) = entry.page_count() {
            rows.push(PropertyRow {
                label: tr(language, TextKey::PageCountLabel).into(),
                value: count.to_string(),
                copy_value: false,
                height_lines: 1,
            });
        }
        window.defer(cx, move |window, cx| {
            if window.has_active_dialog(cx) {
                return;
            }
            let initial_focus = cx.focus_handle();
            let close_focus = initial_focus.clone();
            window.open_dialog(cx, move |dialog, _, _| {
                dialog
                    .title(tr(language, TextKey::PropertiesTitle))
                    .width(px(500.))
                    .centered()
                    .entrance(DialogEntrance::None)
                    .overlay(false)
                    .overlay_closable(false)
                    .child(property_rows(&rows, language))
                    .footer(information_dialog_close(language, &close_focus))
            });
            window.focus(&initial_focus, cx);
        });
    }

    pub(super) fn run_external_tool_for_context(
        &mut self,
        index: usize,
        id: &BookId,
        visible_revision: u64,
        cx: &mut Context<Self>,
    ) {
        let Some(at) = self.visible_grid_index_for_id(id, visible_revision) else {
            return;
        };
        let target_paths =
            self.archive_paths_at_visible_indices(&self.model.context_target_indices(at));
        self.run_external_tool_with_paths(index, target_paths, cx);
    }

    pub(super) fn run_external_tool_for_selection(&mut self, index: usize, cx: &mut Context<Self>) {
        let target_paths = self.archive_paths_at_visible_indices(&self.model.effective_selection());
        self.run_external_tool_with_paths(index, target_paths, cx);
    }

    fn run_external_tool_with_paths(
        &mut self,
        index: usize,
        target_paths: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        if self.external_tool_running.is_some() {
            self.status = "An external tool is already running".into();
            cx.notify();
            return;
        }
        let Some(tool) = self.app_settings.external_tools.get(index).cloned() else {
            return;
        };
        if !enabled_external_tool_indices(&self.app_settings).contains(&index) {
            return;
        }
        let Some(target_path) = target_paths.first().cloned() else {
            self.status = "Select one or more books first".into();
            cx.notify();
            return;
        };
        self.external_request_id = self.external_request_id.saturating_add(1);
        let request_id = self.external_request_id;
        let request = ExternalToolRunRequest {
            request_id,
            tool_index: index,
            tool_name: tool.name.clone(),
            executable: crate::domain::app_settings::normalize_external_tool_executable(
                &tool.executable,
            ),
            args: tool.args,
            background: tool.background,
            target_path: target_path.clone(),
            target_paths,
            accepted_at: Instant::now(),
        };
        if self.external_worker.request(request) {
            self.external_tool_feedback = None;
            self.external_tool_running = Some(ExternalToolRunning {
                request_id,
                tool_index: index,
                tool_name: tool.name.clone(),
                path: target_path,
                background: tool.background,
                tool_config_epoch: self.external_tool_config_epoch,
            });
            self.status = format!("{} running", tool.name);
        } else {
            self.status = "External worker is no longer running".into();
        }
        cx.notify();
    }

    pub(super) fn search_token(&mut self, index: usize, token: &str) {
        web_search::launch(&self.app_settings, index, token);
    }
}
