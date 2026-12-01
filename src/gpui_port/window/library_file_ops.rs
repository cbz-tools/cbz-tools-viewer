use super::*;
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

    pub(super) fn book_settings_targets_at_visible_indices(
        &self,
        indices: &[usize],
    ) -> Vec<(BookId, PathBuf)> {
        let mut indices = indices.to_vec();
        indices.sort_unstable();
        indices.dedup();
        let mut targets = Vec::new();
        for entry in indices
            .iter()
            .filter_map(|&at| self.model.visible_entry(at))
            .filter(|entry| {
                matches!(
                    entry,
                    LibraryEntry::Archive(_) | LibraryEntry::FolderBook(_)
                )
            })
        {
            let Some(id) = entry.thumb_id() else {
                continue;
            };
            if targets.iter().any(|(existing, _)| existing == &id) {
                continue;
            }
            targets.push((id, entry.path().to_path_buf()));
        }
        targets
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
        let row_height = library_grid_row_height(self.app_settings.thumb_h());
        let row_top = (visible_at / self.columns.max(1)) as f32
            * library_grid_row_pitch(self.app_settings.thumb_h());
        let row_bottom = row_top + row_height;
        let viewport_height = (self.grid_scroll.bounds().size.height / px(1.)).max(row_height);
        let current_top = (-(self.grid_scroll.offset().y / px(1.))).max(0.0);
        let next_top = if row_top < current_top {
            row_top
        } else if row_bottom > current_top + viewport_height {
            row_bottom - viewport_height
        } else {
            current_top
        };
        let scroll_changed = (next_top - current_top).abs() > 0.5;
        if scroll_changed {
            self.grid_scroll
                .set_offset(point(px(0.), px(-next_top.max(0.))));
        }
        scroll_changed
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
        if remove_descendants {
            self.model.remove_entries_under_paths(&[path.to_path_buf()]);
        } else {
            self.model.remove_entries_by_paths(&[path.to_path_buf()]);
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
        if !matches!(entry.as_ref(), Some(LibraryEntry::ImageFile(_))) {
            SettingsStore::remove_path_from_disk(path);
            self.model.remove_book_settings(path);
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
        let language = self.app_settings.ui_language;
        let parent = cx.entity();
        let initial = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
        let cursor_position = initial.chars().count() as u32;
        let dialog = cx.new(|cx| RenameWindow {
            parent,
            target_path: path,
            target_book_id,
            target_revision,
            input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(tr(language, TextKey::NewFileNameHint))
                    .default_value(initial)
            }),
            language,
            focus: cx.focus_handle(),
        });
        let input = dialog.read(cx).input.clone();
        input.update(cx, |input, cx| {
            input.set_cursor_position(
                gpui_kit::component::input::Position::new(0, cursor_position),
                window,
                cx,
            );
        });
        let focus = dialog.read(cx).input.read(cx).focus_handle(cx);
        self.rename_dialog = Some(dialog);
        window.focus(&focus, cx);
        cx.notify();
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
        if self.paths_at_visible_indices(&indices).is_empty() {
            return;
        }
        self.pending_confirmation = Some(LibraryConfirmation::Delete(indices));
        self.confirmation_choice = LibraryConfirmationChoice::Confirm;
        window.focus(&self.confirmation_action_focus, cx);
        cx.notify();
    }

    pub(super) fn commit_delete_selected(
        &mut self,
        mut indices: Vec<usize>,
        cx: &mut Context<Self>,
    ) {
        indices.sort_unstable();
        indices.dedup();
        let paths = self.paths_at_visible_indices(&indices);
        if paths.is_empty() {
            return;
        }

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
        let mut deleted_directory = false;
        let mut error = None;
        for path in &paths {
            if self.model.entries.iter().any(|entry| {
                matches!(
                    entry,
                    LibraryEntry::VideoFile(video) if video.path.as_ref() == path.as_path()
                )
            }) {
                tracing::debug!(path = %path.display(), "video delete");
            }
            let was_directory = path.is_dir();
            deleted_directory |= was_directory;
            if let Err(delete_error) = crate::infra::fs::delete_path(path) {
                tracing::error!(
                    "delete failed: {} kind={} — {delete_error}",
                    path.display(),
                    if was_directory { "folder" } else { "file" }
                );
                error = Some(anyhow::Error::from(delete_error));
                break;
            }
            tracing::info!(
                "deleted: {} kind={}",
                path.display(),
                if was_directory { "folder" } else { "file" }
            );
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
            self.status = match error {
                Some(error) => format!("File operation failed: {error:#}"),
                None => format!("Deleted {} item(s)", deleted_paths.len()),
            };
            cx.notify();
            let _ = deleted_directory;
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

    pub(super) fn reset_selected_book_settings(&mut self, cx: &mut Context<Self>) {
        self.begin_reset_book_settings(self.model.effective_selection(), cx);
    }

    pub(super) fn begin_reset_book_settings(
        &mut self,
        indices: Vec<usize>,
        cx: &mut Context<Self>,
    ) {
        let indices = indices
            .into_iter()
            .filter(|&at| {
                self.model.visible_entry(at).is_some_and(|entry| {
                    matches!(
                        entry,
                        LibraryEntry::Archive(_) | LibraryEntry::FolderBook(_)
                    ) && entry.thumb_id().is_some()
                })
            })
            .collect::<Vec<_>>();
        if indices.is_empty() {
            self.status = "Select one or more books first".into();
            cx.notify();
            return;
        }
        self.pending_confirmation = Some(LibraryConfirmation::ResetBookSettings(indices));
        self.confirmation_choice = LibraryConfirmationChoice::Confirm;
        cx.notify();
    }

    pub(super) fn confirm_pending_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(action) = self.pending_confirmation.take() else {
            return;
        };
        self.confirmation_choice = LibraryConfirmationChoice::Confirm;
        match action {
            LibraryConfirmation::Delete(indices) => self.commit_delete_selected(indices, cx),
            LibraryConfirmation::ResetBookSettings(indices) => {
                let targets = self.book_settings_targets_at_visible_indices(&indices);
                if targets.is_empty() {
                    window.focus(&self.focus, cx);
                    return;
                }
                for (id, path) in &targets {
                    SettingsStore::remove_path_from_disk(path);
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
                    for (id, _) in &targets {
                        crate::infra::cache::remove_disk_thumbs_by_id(id);
                        crate::infra::cache::remove_disk_page_maps_by_id(id);
                        crate::infra::cache::remove_artifact_failures_by_id(id);
                    }
                }
                for (_, path) in &targets {
                    self.clear_history_thumbnail_state_for_path(path, cx);
                    self.model.remove_book_settings(path);
                }
                self.model.rebuild_visible();
                for (id, _) in &targets {
                    self.update_background_thumbnail_job_for(id, cx);
                }
                self.status = format!("Reset settings of {} book(s)", targets.len());
                cx.notify();
            }
            LibraryConfirmation::UnregisterDirectory(path) => {
                self.model.unpin_directory(&path);
                cx.notify();
            }
            LibraryConfirmation::AddedHistorySaveFailed => {
                self.retry_added_history_save_and_close(cx);
            }
        }
        window.focus(&self.focus, cx);
    }

    pub(super) fn cancel_pending_confirmation(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pending_confirmation = None;
        self.confirmation_choice = LibraryConfirmationChoice::Confirm;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(super) fn move_confirmation_choice(&mut self, to_cancel: bool) {
        self.confirmation_choice = if to_cancel {
            LibraryConfirmationChoice::Cancel
        } else {
            LibraryConfirmationChoice::Confirm
        };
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

    pub(super) fn assign_group_indices(
        &mut self,
        indices: &[usize],
        group: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let paths = self.archive_paths_at_visible_indices(indices);
        self.assign_group_paths(&paths, group, cx);
    }

    pub(super) fn open_group_dialog(
        &mut self,
        _at: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let indices = self
            .model
            .effective_selection()
            .into_iter()
            .filter(|&index| {
                self.model
                    .visible_entry(index)
                    .is_some_and(|entry| matches!(entry, LibraryEntry::Archive(_)))
            })
            .collect::<Vec<_>>();
        if indices.is_empty() {
            self.status = "Select one or more archives first".into();
            cx.notify();
            return;
        }
        let language = self.app_settings.ui_language;
        let parent = cx.entity();
        let dialog = cx.new(|cx| {
            let input = cx.new(|cx| {
                InputState::new(window, cx).placeholder(tr(language, TextKey::GroupNameHint))
            });
            let input_subscription = cx.subscribe(&input, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            });
            GroupDialogWindow {
                parent,
                indices,
                input,
                _input_subscription: input_subscription,
                language,
                focus: cx.focus_handle(),
            }
        });
        let focus = dialog.read(cx).input.read(cx).focus_handle(cx);
        self.group_dialog = Some(dialog);
        window.focus(&focus, cx);
        cx.notify();
    }

    pub(super) fn open_properties(
        &mut self,
        entry: &LibraryEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
        let parent = cx.entity();
        let dialog = cx.new(|cx| PropertiesWindow {
            parent,
            rows,
            language,
            focus: cx.focus_handle(),
            title_close_focus: cx.focus_handle(),
            close_focus: cx.focus_handle(),
        });
        let focus = dialog.read(cx).close_focus.clone();
        self.properties_dialog = Some(dialog);
        window.focus(&focus, cx);
        cx.notify();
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
