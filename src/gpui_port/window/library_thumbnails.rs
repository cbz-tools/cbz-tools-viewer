use super::*;
pub(super) const BACKGROUND_THUMBNAIL_PREPARATION_BATCH_SIZE: usize = 64;

#[derive(Clone)]
pub(super) enum BackgroundThumbnailCandidate {
    Image(ThumbTask),
    Video(VideoThumbTask),
}

impl BackgroundThumbnailCandidate {
    fn book_id(&self) -> &BookId {
        match self {
            Self::Image(task) => &task.book_id,
            Self::Video(task) => &task.book_id,
        }
    }
}

pub(super) fn prepare_background_thumbnail_jobs(
    candidates: Vec<BackgroundThumbnailCandidate>,
    cache: Option<Arc<DiskCache>>,
    artifact_gate: Arc<RwLock<()>>,
) -> Vec<(BackgroundThumbnailCandidate, Option<BackgroundArtifactJob>)> {
    candidates
        .into_iter()
        .map(|candidate| {
            let job = match &candidate {
                BackgroundThumbnailCandidate::Image(task) => {
                    let cache_hit = !task.bypass_cache
                        && cache.as_ref().is_some_and(|cache| {
                            let _artifact_guard = artifact_gate.read();
                            cache.has_thumb(
                                &task.book_id,
                                task.expected_size,
                                task.expected_modified,
                            )
                        });
                    Some(BackgroundArtifactJob::Image {
                        task: task.clone(),
                        page_map_only: cache_hit,
                    })
                }
                BackgroundThumbnailCandidate::Video(task) => {
                    let cache_hit = cache.as_ref().is_some_and(|cache| {
                        let _artifact_guard = artifact_gate.read();
                        cache.has_thumb(&task.book_id, task.expected_size, task.expected_modified)
                    });
                    (!cache_hit).then(|| BackgroundArtifactJob::Video(task.clone()))
                }
            };
            (candidate, job)
        })
        .collect()
}

pub(super) fn background_thumbnail_candidate_is_current(
    window: &LibraryWindow,
    candidate: &BackgroundThumbnailCandidate,
) -> bool {
    let id = candidate.book_id();
    if window.thumbnail_store.has_thumbnail(id)
        || window.thumbnail_store.has_thumbnail_load_in_flight(id)
        || window.thumbnail_store.is_failed(id)
    {
        return false;
    }
    let Some(snapshot) = window.model.source_snapshots.get(id) else {
        return false;
    };
    let Some(entry) = window.model.entry_for_selection(id) else {
        return false;
    };
    if entry.path() != snapshot.path.as_ref() {
        return false;
    }
    match candidate {
        BackgroundThumbnailCandidate::Image(task) => {
            !matches!(entry, LibraryEntry::Folder(_) | LibraryEntry::VideoFile(_))
                && entry.thumb_id_ref() == Some(id)
                && snapshot.path.as_ref() == task.path.as_ref()
                && snapshot.size == task.expected_size
                && snapshot.modified == task.expected_modified
                && task.target_width == AppSettings::storage_width()
                && task.bypass_cache == window.thumbnail_store.force_reload_enabled(id)
                && task.cover_setting
                    == window
                        .model
                        .book_settings
                        .get(book_settings_path_ref(entry.path()))
                        .cover_setting
        }
        BackgroundThumbnailCandidate::Video(task) => {
            matches!(entry, LibraryEntry::VideoFile(_))
                && snapshot.path.as_ref() == task.path.as_ref()
                && snapshot.size == task.expected_size
                && snapshot.modified == task.expected_modified
                && task.target_width == AppSettings::storage_width()
        }
    }
}

pub(super) enum BackgroundThumbnailPreparationWork {
    Full {
        plan_revision: u64,
        candidates: Vec<BackgroundThumbnailCandidate>,
    },
    Book {
        plan_revision: u64,
        id: BookId,
        candidate: Option<BackgroundThumbnailCandidate>,
    },
}

impl LibraryWindow {
    pub(super) fn retire_thumbnail_image(
        &mut self,
        image: Arc<RenderImage>,
        cx: &mut Context<Self>,
    ) {
        if self.thumbnail_store.queue_image_drop(image) {
            self.schedule_thumbnail_drop_retry(cx);
            // Retiring an image changes the library tree; let GPUI release the old render
            // elements so the render-time flush can complete without waiting for input.
            cx.notify();
        }
    }

    pub(super) fn flush_pending_thumbnail_image_drops(&mut self, window: &mut Window) -> bool {
        let images = self.thumbnail_store.take_pending_image_drops();
        if images.is_empty() {
            return self.thumbnail_store.retry_pending_image_drops(Vec::new());
        }
        let mut seen = HashSet::new();
        let mut pending = Vec::new();
        for image in images {
            if !seen.insert(image.id.0) {
                continue;
            }
            if Arc::strong_count(&image) > 1 {
                pending.push(image);
                continue;
            }
            let drop_result = window.drop_image(Arc::clone(&image));
            let should_retry = drop_result.is_err();
            if should_retry {
                pending.push(image);
            }
        }
        self.thumbnail_store.retry_pending_image_drops(pending)
    }

    pub(super) fn schedule_thumbnail_drop_retry(&mut self, cx: &mut Context<Self>) {
        if self.thumbnail_store.pending_image_drop_count() == 0
            || self.thumbnail_store.drop_retry_is_scheduled()
        {
            return;
        }
        // Render-time flushes are event-driven first. If another GPUI owner still holds the
        // Arc, repeat at a capped one-second cadence until its reference is released; the task
        // is owned by this Window entity, so closing the Window cancels the wait.
        let delay_index = self
            .thumbnail_store
            .drop_retry_delay_index(THUMBNAIL_DROP_RETRY_DELAYS.len());
        let delay = THUMBNAIL_DROP_RETRY_DELAYS[delay_index];
        let weak = cx.entity().downgrade();
        let close_cleanup = weak.clone();
        let window_handle = self.window_handle;
        self.thumbnail_store
            .set_drop_retry_task(cx.spawn(async move |_, cx: &mut AsyncApp| {
                let timer = cx.background_executor().timer(delay);
                timer.await;
                if cx
                    .update_window(window_handle, |_, window, app| {
                        let _ = weak.update(app, |this, cx| {
                            this.thumbnail_store.take_drop_retry_task();
                            if this.flush_pending_thumbnail_image_drops(window) {
                                this.thumbnail_store
                                    .advance_drop_retry_attempt(THUMBNAIL_DROP_RETRY_DELAYS.len());
                                this.schedule_thumbnail_drop_retry(cx);
                            }
                        });
                    })
                    .is_err()
                {
                    let _ = close_cleanup.update(cx, |this, _| {
                        this.thumbnail_store.clear_drop_retry_state();
                    });
                }
            }));
    }

    pub(super) fn clear_history_thumbnails(&mut self, cx: &mut Context<Self>) {
        self.history_cache_revision = self.history_cache_revision.wrapping_add(1);
        self.history_demand_key = None;
        let images = self.thumbnail_store.invalidate_history_images();
        for image in images {
            self.retire_thumbnail_image(image, cx);
        }
    }

    pub(super) fn cache_history_thumbnail(
        &mut self,
        key: String,
        image: Arc<RenderImage>,
        cx: &mut Context<Self>,
    ) {
        if let Some(replaced) = self.thumbnail_store.cache_history_image(key, image.clone())
            && !Arc::ptr_eq(&replaced, &image)
        {
            self.retire_thumbnail_image(replaced, cx);
        }
    }

    pub(super) fn retain_history_thumbnail_images(
        &mut self,
        keep: impl FnMut(&str) -> bool,
        cx: &mut Context<Self>,
    ) {
        for image in self.thumbnail_store.retain_history_images(keep) {
            self.retire_thumbnail_image(image, cx);
        }
    }

    pub(super) fn set_preview_image(
        &mut self,
        id: BookId,
        image: Arc<RenderImage>,
        cx: &mut Context<Self>,
    ) {
        let replaced = self.preview.replace_image(id, image.clone());
        if let Some(replaced) = replaced
            && !Arc::ptr_eq(&replaced, &image)
        {
            self.retire_thumbnail_image(replaced, cx);
        }
    }

    pub(super) fn clear_preview_image(&mut self, cx: &mut Context<Self>) {
        if let Some(image) = self.preview.take_image() {
            self.retire_thumbnail_image(image, cx);
        }
    }

    pub(super) fn clear_thumbnails(&mut self, cx: &mut Context<Self>) {
        self.visible_artifact_demand_key = None;
        let images = self.thumbnail_store.clear_thumbnail_images();
        for image in images {
            self.retire_thumbnail_image(image, cx);
        }
    }

    pub(super) fn remove_cached_thumbnail(&mut self, id: &BookId, cx: &mut Context<Self>) {
        let (removed_image, _) = self.thumbnail_store.remove_thumbnail_image(id);
        if let Some(image) = removed_image {
            self.retire_thumbnail_image(image, cx);
        }
    }

    pub(super) fn set_thumbnail_failure(&mut self, id: &BookId, failed: bool) {
        self.thumbnail_store.set_failed(id, failed);
        self.model.set_navigation_thumbnail_failure(id, failed);
    }

    pub(super) fn clear_failed_thumbnails(&mut self) {
        self.thumbnail_store.clear_failed();
        self.model.clear_navigation_thumbnail_failures();
    }

    pub(super) fn refresh_for_cover_changed(
        &mut self,
        current_path: &Path,
        cx: &mut Context<Self>,
    ) {
        let settings_path = crate::domain::archive_settings::book_settings_path(current_path);
        self.model.reload_book_settings();
        let entry = self
            .model
            .entries
            .iter()
            .find(|entry| {
                matches!(
                    entry,
                    LibraryEntry::Archive(_) | LibraryEntry::FolderBook(_)
                ) && crate::util::path_eq::paths_equivalent_for_selection(
                    crate::domain::archive_settings::book_settings_path_ref(entry.path()),
                    settings_path.as_path(),
                )
            })
            .cloned();
        let book_id = entry
            .as_ref()
            .and_then(LibraryEntry::thumb_id)
            .unwrap_or_else(|| BookId::from_path(settings_path.as_path()));

        self.thumb_worker.invalidate_book_thumbnail(book_id.clone());
        {
            let _artifact_guard = self.artifact_gate.write();
            if let Some(cache) = self.thumb_disk_cache.as_ref() {
                let _ = cache.remove_thumbs_by_id(&book_id);
            }
        }
        self.remove_cached_thumbnail(&book_id, cx);
        self.thumbnail_store.clear_ready(&book_id);
        self.thumbnail_store.clear_loading(&book_id);
        self.set_thumbnail_failure(&book_id, false);

        self.clear_history_thumbnail_state_for_path(settings_path.as_path(), cx);

        if self.preview.target.as_ref() == Some(&book_id) {
            self.stop_preview(cx);
        }
        if let Some(entry) = entry {
            let _ = self.model.note_thumbnail_state(&entry);
            self.thumbnail_store.set_force_reload(book_id.clone(), true);
        }
        self.update_background_thumbnail_job_for(&book_id, cx);
    }

    pub(super) fn cache_thumbnail(
        &mut self,
        id: BookId,
        image: Arc<RenderImage>,
        byte_cost: usize,
        cx: &mut Context<Self>,
    ) {
        self.remove_cached_thumbnail(&id, cx);
        self.thumbnail_store
            .insert_thumbnail_image(id, image, byte_cost);
    }

    pub(super) fn replace_background_thumbnail_jobs(&mut self, cx: &mut Context<Self>) {
        let key = BackgroundThumbnailJobsKey {
            entries_revision: self.model.entries_revision(),
            scan_generation: self.model.scan_generation,
            thumbnail_cache_revision: self.thumbnail_store.thumbnail_cache_revision(),
        };
        let Some(plan_revision) = self.thumbnail_store.begin_background_job_rebuild(key) else {
            if self.app_settings.library_view_mode == LibraryViewMode::Details {
                self.publish_empty_card_priority_sets();
            }
            return;
        };
        self.thumb_worker
            .replace_background_artifact_jobs(Vec::new(), plan_revision);
        if self.app_settings.library_view_mode == LibraryViewMode::Details {
            self.publish_empty_card_priority_sets();
        }
        self.schedule_background_thumbnail_job_preparation(cx);
    }

    pub(super) fn cancel_background_thumbnail_job_preparation(&mut self) {
        let plan_revision = self.thumbnail_store.cancel_background_job_preparation();
        self.thumb_worker
            .replace_background_artifact_jobs(Vec::new(), plan_revision);
    }

    pub(super) fn update_background_thumbnail_job_for(
        &mut self,
        id: &BookId,
        cx: &mut Context<Self>,
    ) {
        let plan_revision = self.thumbnail_store.background_jobs_plan_revision();
        self.thumb_worker
            .update_background_artifact_job(id.clone(), None, plan_revision);
        self.thumbnail_store
            .queue_background_book_update(id.clone());
        self.schedule_background_thumbnail_job_preparation(cx);
    }

    pub(super) fn cancel_background_thumbnail_job_for(&self, id: &BookId) {
        let plan_revision = self.thumbnail_store.background_jobs_plan_revision();
        self.thumb_worker
            .update_background_artifact_job(id.clone(), None, plan_revision);
    }

    pub(super) fn schedule_background_thumbnail_job_preparation(&mut self, cx: &mut Context<Self>) {
        if !self.thumbnail_store.try_start_background_job_preparation() {
            return;
        }
        let weak = cx.entity().downgrade();
        let task = cx.spawn(async move |_, cx: &mut AsyncApp| {
            loop {
                let work = match weak.update(cx, |this, _| {
                    this.take_background_thumbnail_preparation_work()
                }) {
                    Ok(work) => work,
                    Err(_) => break,
                };
                let Some(work) = work else {
                    break;
                };
                match work {
                    BackgroundThumbnailPreparationWork::Full {
                        plan_revision,
                        candidates,
                    } => {
                        let (cache, artifact_gate) = match weak.update(cx, |this, _| {
                            (
                                this.thumb_disk_cache.clone(),
                                Arc::clone(&this.artifact_gate),
                            )
                        }) {
                            Ok(resources) => resources,
                            Err(_) => break,
                        };
                        let prepared = cx
                            .background_spawn(async move {
                                prepare_background_thumbnail_jobs(candidates, cache, artifact_gate)
                            })
                            .await;
                        let _ = weak.update(cx, |this, _| {
                            if this.thumbnail_store.background_jobs_plan_revision() != plan_revision
                            {
                                return;
                            }
                            let mut jobs = Vec::new();
                            for (candidate, job) in prepared {
                                let id = candidate.book_id();
                                if this.thumbnail_store.background_book_update_is_pending(id)
                                    || !background_thumbnail_candidate_is_current(this, &candidate)
                                {
                                    continue;
                                }
                                if let Some(job) = job {
                                    jobs.push(job);
                                }
                            }
                            if !jobs.is_empty() {
                                this.thumb_worker
                                    .append_background_artifact_jobs(jobs, plan_revision);
                            }
                        });
                    }
                    BackgroundThumbnailPreparationWork::Book {
                        plan_revision,
                        id,
                        candidate,
                    } => {
                        let Some(candidate) = candidate else {
                            continue;
                        };
                        let (cache, artifact_gate) = match weak.update(cx, |this, _| {
                            (
                                this.thumb_disk_cache.clone(),
                                Arc::clone(&this.artifact_gate),
                            )
                        }) {
                            Ok(resources) => resources,
                            Err(_) => break,
                        };
                        let prepared = cx
                            .background_spawn(async move {
                                prepare_background_thumbnail_jobs(
                                    vec![candidate],
                                    cache,
                                    artifact_gate,
                                )
                            })
                            .await;
                        let Some((candidate, job)) = prepared.into_iter().next() else {
                            continue;
                        };
                        let _ = weak.update(cx, |this, _| {
                            if this.thumbnail_store.background_jobs_plan_revision() == plan_revision
                                && !this.thumbnail_store.background_book_update_is_pending(&id)
                                && background_thumbnail_candidate_is_current(this, &candidate)
                            {
                                this.thumb_worker.update_background_artifact_job(
                                    id.clone(),
                                    job,
                                    plan_revision,
                                );
                            }
                        });
                    }
                }
            }
            let _ = weak.update(cx, |this, cx| {
                this.thumbnail_store.take_background_job_preparation_task();
                this.thumbnail_store.finish_background_job_preparation();
                if this.thumbnail_store.has_background_job_preparation_work() {
                    this.schedule_background_thumbnail_job_preparation(cx);
                }
            });
        });
        self.thumbnail_store
            .set_background_job_preparation_task(task);
    }

    pub(super) fn take_background_thumbnail_preparation_work(
        &mut self,
    ) -> Option<BackgroundThumbnailPreparationWork> {
        loop {
            let plan_revision = self.thumbnail_store.background_jobs_plan_revision();
            if let Some(id) = self.thumbnail_store.take_background_book_update() {
                let candidate = self
                    .model
                    .entry_for_selection(&id)
                    .and_then(|entry| self.background_thumbnail_candidate_for_entry(entry));
                return Some(BackgroundThumbnailPreparationWork::Book {
                    plan_revision,
                    id,
                    candidate,
                });
            }
            let start = self
                .thumbnail_store
                .background_full_rebuild_cursor(self.model.entries_revision())?;
            if start >= self.model.entries.len() {
                self.thumbnail_store.finish_background_full_rebuild();
                continue;
            }
            let end = start
                .saturating_add(BACKGROUND_THUMBNAIL_PREPARATION_BATCH_SIZE)
                .min(self.model.entries.len());
            self.thumbnail_store
                .advance_background_full_rebuild_cursor(end);
            let candidates = self.model.entries[start..end]
                .iter()
                .filter_map(|entry| self.background_thumbnail_candidate_for_entry(entry))
                .collect();
            return Some(BackgroundThumbnailPreparationWork::Full {
                plan_revision,
                candidates,
            });
        }
    }

    pub(super) fn background_thumbnail_candidate_for_entry(
        &self,
        entry: &LibraryEntry,
    ) -> Option<BackgroundThumbnailCandidate> {
        if matches!(entry, LibraryEntry::Folder(_)) {
            return None;
        }
        let id = match entry {
            LibraryEntry::VideoFile(video) => video.id.clone(),
            _ => entry.thumb_id()?,
        };
        if self.thumbnail_store.has_thumbnail(&id)
            || self.thumbnail_store.has_thumbnail_load_in_flight(&id)
            || self.thumbnail_store.is_failed(&id)
        {
            return None;
        }
        let snapshot = self.model.source_snapshots.get(&id)?;
        let target_width = AppSettings::storage_width();
        Some(match entry {
            LibraryEntry::VideoFile(_) => BackgroundThumbnailCandidate::Video(VideoThumbTask {
                book_id: id,
                path: Arc::clone(&snapshot.path),
                target_width,
                expected_size: snapshot.size,
                expected_modified: snapshot.modified,
                book_artifact_generation: 0,
            }),
            _ => {
                let bypass_cache = self.thumbnail_store.force_reload_enabled(&id);
                BackgroundThumbnailCandidate::Image(ThumbTask {
                    book_id: id,
                    path: Arc::clone(&snapshot.path),
                    cover_setting: self
                        .model
                        .book_settings
                        .get(book_settings_path_ref(entry.path()))
                        .cover_setting,
                    target_width,
                    expected_size: snapshot.size,
                    expected_modified: snapshot.modified,
                    bypass_cache,
                    book_artifact_generation: 0,
                    thumbnail_generation: 0,
                })
            }
        })
    }

    pub(super) fn update_visible_artifact_ids_for_rows(
        &mut self,
        visible_rows: std::ops::Range<usize>,
        geometry: LibraryGridGeometry,
        cx: &mut Context<Self>,
    ) {
        let viewport_height = self.grid_scroll.bounds().size.height / px(1.);
        let viewport_width = self.grid_scroll.bounds().size.width / px(1.);
        let row_count = geometry.row_count(self.model.visible_count());
        if row_count == 0 {
            self.thumbnail_store.invalidate_keep_plan();
            self.clear_visible_artifact_ids();
            self.replace_visible_display_tasks(Vec::new());
            return;
        }
        if !viewport_height.is_finite() || viewport_height <= 0.0 {
            self.thumbnail_store.invalidate_keep_plan();
            self.clear_visible_artifact_ids();
            self.replace_visible_display_tasks(Vec::new());
            return;
        }
        let item_count = self.model.visible_count();
        let visible_items = geometry.item_range_for_rows(visible_rows.clone(), item_count);
        let first = visible_items.start;
        let last = visible_items.end;
        if first >= last {
            self.thumbnail_store.invalidate_keep_plan();
            self.clear_visible_artifact_ids();
            self.replace_visible_display_tasks(Vec::new());
            return;
        }
        let thumbnail_state_entries = (first..last)
            .filter_map(|at| self.model.visible_entry(at))
            .filter(|entry| {
                matches!(
                    entry,
                    LibraryEntry::FolderBook(_) | LibraryEntry::ImageFile(_)
                )
            })
            .filter(|entry| self.source_revision_for_entry(entry).is_some())
            .cloned()
            .collect::<Vec<_>>();
        for entry in &thumbnail_state_entries {
            if self.model.note_thumbnail_state(entry) {
                cx.notify();
            }
        }
        let ids = (first..last)
            .filter_map(|at| self.model.visible_entry(at))
            .filter_map(|entry| match entry {
                LibraryEntry::VideoFile(video) => Some(video.id.clone()),
                _ => entry.thumb_id(),
            })
            .collect::<HashSet<_>>();
        if self.thumbnail_store.replace_visible_artifacts(ids.clone()) {
            self.thumb_worker.set_visible_artifact_ids(ids);
        }
        let page_rows = library_grid_page_rows(viewport_height, geometry.row_pitch);
        let requested_rows = library_prefetch_row_range(visible_rows, row_count, page_rows);
        let requested_items = geometry.item_range_for_rows(requested_rows, item_count);
        let requested_first = requested_items.start;
        let requested_end = requested_items.end;
        for at in requested_first..requested_end {
            if let Some(entry) = self.model.visible_entry(at) {
                card_page_map_failed(
                    entry,
                    self.artifact_failure_cache.as_ref(),
                    &self.model,
                    &mut self.page_map_failure_cache,
                    &mut self.page_map_failure_revision,
                );
            }
        }

        let visible_video_entries = (first..last)
            .filter_map(|at| self.model.visible_entry(at))
            .filter(|entry| matches!(entry, LibraryEntry::VideoFile(_)))
            .cloned()
            .collect::<Vec<_>>();
        for entry in &visible_video_entries {
            self.request_cover(entry);
        }
        let prefetch_ids = (requested_first..first)
            .chain(last..requested_end)
            .filter_map(|at| self.model.visible_entry(at))
            .filter_map(|entry| match entry {
                LibraryEntry::VideoFile(video) => Some(video.id.clone()),
                _ => entry.thumb_id(),
            })
            .collect::<HashSet<_>>();
        if self
            .thumbnail_store
            .replace_prefetch_artifacts(prefetch_ids.clone())
        {
            self.thumb_worker.set_prefetch_artifact_ids(prefetch_ids);
        }
        let keep_plan = ThumbnailKeepPlanKey {
            requested_first,
            requested_last: requested_end - 1,
            visible_first: first,
            visible_last: last - 1,
            visible_revision: self.model.visible_revision(),
            thumbnail_cache_revision: self.thumbnail_store.thumbnail_cache_revision(),
            viewport_width: viewport_width.to_bits(),
            viewport_height: viewport_height.to_bits(),
            thumb_width: self.app_settings.thumb_w().to_bits(),
            thumb_height: self.app_settings.thumb_h().to_bits(),
            columns: geometry.columns,
        };
        self.evict_thumbnails_outside_keep_range(
            keep_plan,
            requested_first..=requested_end - 1,
            first..=last - 1,
            cx,
        );

        let target_width = AppSettings::storage_width();
        let mut visible_tasks = Vec::new();
        let mut visible_keys = Vec::new();
        let mut prefetch_tasks = Vec::new();
        let mut prefetch_keys = Vec::new();
        for at in requested_first..requested_end {
            let Some(entry) = self.model.visible_entry(at) else {
                continue;
            };
            if matches!(entry, LibraryEntry::Folder(_) | LibraryEntry::VideoFile(_)) {
                continue;
            }
            let Some(book_id) = entry.thumb_id() else {
                continue;
            };
            if self.thumbnail_store.has_thumbnail(&book_id)
                || self.thumbnail_store.is_failed(&book_id)
            {
                continue;
            }
            let Some((path, expected_size, expected_modified)) =
                self.source_revision_for_entry(entry)
            else {
                continue;
            };
            let cover_setting = self
                .model
                .book_settings
                .get(book_settings_path_ref(entry.path()))
                .cover_setting;
            let key = DisplayThumbTaskKey {
                book_id: book_id.clone(),
                path: path.to_path_buf(),
                cover_setting,
                target_width,
                expected_size,
                expected_modified,
                bypass_cache: self.thumbnail_store.force_reload_enabled(&book_id),
            };
            let bypass_cache = key.bypass_cache;
            let task = ThumbTask {
                book_id,
                path,
                cover_setting,
                target_width,
                expected_size,
                expected_modified,
                bypass_cache,
                book_artifact_generation: 0,
                thumbnail_generation: 0,
            };
            if (first..last).contains(&at) {
                visible_keys.push(key);
                visible_tasks.push(task);
            } else {
                prefetch_keys.push(key);
                prefetch_tasks.push(task);
            }
        }
        self.replace_display_tasks_with_keys(
            visible_tasks,
            visible_keys,
            prefetch_tasks,
            prefetch_keys,
        );
    }

    pub(super) fn clear_card_thumbnail_display_demand(&mut self) {
        self.visible_artifact_reconcile_generation =
            self.visible_artifact_reconcile_generation.wrapping_add(1);
        self.visible_artifact_reconcile_scheduled = false;
        self.visible_artifact_demand_key = None;
        self.replace_visible_display_tasks(Vec::new());
    }

    pub(super) fn schedule_visible_artifact_reconcile(&mut self, cx: &mut Context<Self>) {
        if self.app_settings.library_view_mode == LibraryViewMode::Details {
            return;
        }
        let Some(geometry) = self.thumbnail_demand_geometry() else {
            return;
        };
        let key = self.visible_artifact_demand_key_for(geometry);
        if self.visible_artifact_demand_key == Some(key) {
            return;
        }
        if self.visible_artifact_reconcile_scheduled {
            return;
        }
        self.visible_artifact_reconcile_scheduled = true;
        let generation = self.visible_artifact_reconcile_generation;
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx: &mut AsyncApp| {
            let _ = weak.update(cx, |this, cx| {
                if this.visible_artifact_reconcile_generation != generation {
                    return;
                }
                this.visible_artifact_reconcile_scheduled = false;
                let Some(geometry) = this.thumbnail_demand_geometry() else {
                    this.visible_artifact_demand_key = None;
                    return;
                };
                let viewport_height = this.grid_scroll.bounds().size.height / px(1.);
                let scroll_offset_y = this.grid_scroll.offset().y / px(1.);
                let Some(visible_rows) = geometry.visible_rows(
                    scroll_offset_y,
                    viewport_height,
                    this.model.visible_count(),
                ) else {
                    this.update_visible_artifact_ids_for_rows(0..0, geometry, cx);
                    this.visible_artifact_demand_key =
                        Some(this.visible_artifact_demand_key_for(geometry));
                    return;
                };
                this.update_visible_artifact_ids_for_rows(visible_rows, geometry, cx);
                this.visible_artifact_demand_key =
                    Some(this.visible_artifact_demand_key_for(geometry));
            });
        })
        .detach();
    }

    fn thumbnail_demand_geometry(&self) -> Option<LibraryGridGeometry> {
        match self.app_settings.library_view_mode {
            LibraryViewMode::Details => None,
            LibraryViewMode::CardsHudOn | LibraryViewMode::CardsHudOff => self.grid_geometry,
        }
    }

    pub(super) fn current_visible_artifact_demand_key(&self) -> Option<VisibleArtifactDemandKey> {
        self.thumbnail_demand_geometry()
            .map(|geometry| self.visible_artifact_demand_key_for(geometry))
    }

    pub(super) fn visible_artifact_demand_key_for(
        &self,
        geometry: LibraryGridGeometry,
    ) -> VisibleArtifactDemandKey {
        let bounds = self.grid_scroll.bounds();
        let viewport_width = bounds.size.width / px(1.);
        let viewport_height = bounds.size.height / px(1.);
        let scroll_y = (-(self.grid_scroll.offset().y / px(1.))).max(0.0);
        VisibleArtifactDemandKey {
            scroll_y: scroll_y.to_bits(),
            viewport_width: viewport_width.to_bits(),
            viewport_height: viewport_height.to_bits(),
            visible_revision: self.model.visible_revision(),
            cache_revision: self.thumbnail_store.thumbnail_cache_revision(),
            view_mode: self.app_settings.library_view_mode,
            thumb_width: geometry.thumb_width.to_bits(),
            thumb_height: geometry.thumb_height.to_bits(),
            columns: geometry.columns,
        }
    }

    pub(super) fn clear_visible_artifact_ids(&mut self) {
        if self.thumbnail_store.clear_visible_artifacts() {
            self.thumb_worker.set_visible_artifact_ids(HashSet::new());
        }
        self.clear_prefetch_artifact_ids();
    }

    pub(super) fn publish_empty_card_priority_sets(&mut self) {
        self.thumbnail_store.clear_visible_artifacts();
        self.thumbnail_store.clear_prefetch_artifacts();
        self.thumb_worker.set_visible_artifact_ids(HashSet::new());
        self.thumb_worker.set_prefetch_artifact_ids(HashSet::new());
    }

    pub(super) fn clear_prefetch_artifact_ids(&mut self) {
        if self.thumbnail_store.clear_prefetch_artifacts() {
            self.thumb_worker.set_prefetch_artifact_ids(HashSet::new());
        }
    }

    pub(super) fn replace_visible_display_tasks(&mut self, tasks: Vec<ThumbTask>) {
        let keys = tasks.iter().map(DisplayThumbTaskKey::from_task).collect();
        self.replace_display_tasks_with_keys(tasks, keys, Vec::new(), Vec::new());
    }

    pub(super) fn replace_display_tasks_with_keys(
        &mut self,
        visible_tasks: Vec<ThumbTask>,
        visible_keys: Vec<DisplayThumbTaskKey>,
        prefetch_tasks: Vec<ThumbTask>,
        prefetch_keys: Vec<DisplayThumbTaskKey>,
    ) {
        let keys = visible_keys
            .iter()
            .chain(prefetch_keys.iter())
            .cloned()
            .collect::<Vec<_>>();
        for id in self.thumbnail_store.begin_display_demand(keys) {
            self.thumbnail_store.clear_loading(&id);
        }
        let mut eligible_visible_tasks = Vec::with_capacity(visible_tasks.len());
        let mut eligible_prefetch_tasks = Vec::with_capacity(prefetch_tasks.len());
        for (task, eligible_tasks) in visible_tasks
            .into_iter()
            .map(|task| (task, true))
            .chain(prefetch_tasks.into_iter().map(|task| (task, false)))
        {
            let key = self.thumb_worker.display_request_key(&task);
            // The former worker owner may have ended without delivering a
            // terminal message. Re-open only this exact request key.
            self.thumbnail_store
                .reopen_abandoned_display_request(&key, &self.thumb_worker);
            let semantic_key = DisplayThumbTaskKey::from_task(&task);
            if !self
                .thumbnail_store
                .mark_display_request_loading(&task.book_id, &semantic_key)
            {
                continue;
            }
            if eligible_tasks {
                eligible_visible_tasks.push(task);
            } else {
                eligible_prefetch_tasks.push(task);
            }
        }
        // The UI holds each exact request key until it processes a terminal result.
        // Worker completion alone leaves the key outstanding while its result waits
        // in the result channel.
        let current_keys = self
            .thumb_worker
            .reconcile_display_tasks(eligible_visible_tasks, eligible_prefetch_tasks)
            .into_iter()
            .collect::<HashSet<_>>();
        self.thumbnail_store
            .reconcile_outstanding_display_requests(&current_keys, &self.thumb_worker);
    }

    pub(super) fn evict_thumbnails_outside_keep_range(
        &mut self,
        keep_plan: ThumbnailKeepPlanKey,
        requested_range: std::ops::RangeInclusive<usize>,
        visible_range: std::ops::RangeInclusive<usize>,
        cx: &mut Context<Self>,
    ) {
        let Some(evicted) = self.thumbnail_store.plan_thumbnail_evictions(
            keep_plan,
            requested_range,
            visible_range,
            &self.model,
            LIBRARY_THUMB_CACHE_MAX_BYTES,
        ) else {
            return;
        };
        for id in evicted {
            self.remove_cached_thumbnail(&id, cx);
        }
        self.thumbnail_store.commit_thumbnail_keep_plan(keep_plan);
    }

    pub(super) fn start_preview(&mut self, entry: LibraryEntry, cx: &mut Context<Self>) {
        if self.preview.window_suspended {
            return;
        }
        let Some(id) = preview_id(&entry) else {
            return;
        };
        let Some((source, expected_size, expected_modified)) =
            self.source_revision_for_entry(&entry)
        else {
            return;
        };
        let preview_target_changed = self.preview.target.as_ref() != Some(&id);
        let preview_image_identity_before = self.preview_image_identity();
        let (pointer_in_title, normalized_x) = self
            .preview
            .pointer_context
            .as_ref()
            .filter(|context| context.book_id == id)
            .map(|context| (context.in_title_hud, context.normalized_x))
            .unwrap_or((false, 0.0));
        self.thumb_worker.stop_preview();
        let is_video = matches!(&entry, LibraryEntry::VideoFile(_));
        let initial_percent = if is_video {
            if pointer_in_title {
                VIDEO_PREVIEW_FIRST_SCENE_PERCENT.saturating_add(
                    (((normalized_x * f32::from(VIDEO_PREVIEW_SCENE_COUNT)).floor() as u8)
                        .min(VIDEO_PREVIEW_SCENE_COUNT - 1))
                    .saturating_mul(VIDEO_PREVIEW_STEP_PERCENT),
                )
            } else {
                VIDEO_PREVIEW_FIRST_SCENE_PERCENT
            }
        } else {
            0
        };
        self.preview.start_session(
            id.clone(),
            (-(self.grid_scroll.offset().y / px(1.))).max(0.0),
            initial_percent,
            is_video,
            is_video && pointer_in_title,
        );
        self.clear_preview_image(cx);
        let target_width = self.app_settings.clamped_display_w();
        match &entry {
            LibraryEntry::VideoFile(_) => {
                let timeline_start = Instant::now();
                self.preview.start_video_request(timeline_start);
                let started = self.thumb_worker.start_video_preview(VideoPreviewTask {
                    session_id: self.preview.session,
                    book_id: id,
                    path: source,
                    target_width,
                    expected_size,
                    expected_modified,
                    scene_percent: self.preview.percent,
                });
                if !started {
                    // A thumbnail failure-cache hit suppresses decoding synchronously.
                    // Retire the request state so the UI cannot wait for a Worker result.
                    self.preview.fail_video_request(true);
                }
            }
            LibraryEntry::ImageFile(_) => {
                let scrub_bucket = pointer_in_title.then(|| {
                    ((normalized_x * f32::from(GPUI_PREVIEW_SCRUB_BUCKET_COUNT)).floor() as u16)
                        .min(GPUI_PREVIEW_SCRUB_BUCKET_COUNT - 1)
                });
                self.preview.start_animated_request(scrub_bucket);
                self.thumb_worker
                    .start_animated_preview(AnimatedPreviewTask {
                        session_id: self.preview.session,
                        book_id: id,
                        path: source,
                        target_width,
                        expected_size,
                        expected_modified,
                        scrub_bucket,
                        scrub_bucket_count: GPUI_PREVIEW_SCRUB_BUCKET_COUNT,
                        abandon_bucket_mask: 0,
                    });
            }
            LibraryEntry::Archive(_) | LibraryEntry::FolderBook(_) => {
                if let Some(page_count @ 2..) = self.model.static_page_count(&entry)
                    && pointer_in_title
                {
                    let page_index = (normalized_x * (page_count - 1) as f32).round() as u32;
                    self.preview.start_static_request(page_index);
                    self.thumb_worker.start_static_preview(StaticPreviewTask {
                        session_id: self.preview.session,
                        book_id: id,
                        path: source,
                        target_width,
                        expected_size,
                        expected_modified,
                        page_index,
                        page_count,
                    });
                } else {
                    let scrub_bucket = (pointer_in_title
                        && self.model.static_page_count(&entry) == Some(1))
                    .then(|| {
                        ((normalized_x * f32::from(GPUI_PREVIEW_SCRUB_BUCKET_COUNT)).floor() as u16)
                            .min(GPUI_PREVIEW_SCRUB_BUCKET_COUNT - 1)
                    });
                    self.preview.start_animated_request(scrub_bucket);
                    self.thumb_worker
                        .start_animated_preview(AnimatedPreviewTask {
                            session_id: self.preview.session,
                            book_id: id,
                            path: source,
                            target_width,
                            expected_size,
                            expected_modified,
                            scrub_bucket,
                            scrub_bucket_count: GPUI_PREVIEW_SCRUB_BUCKET_COUNT,
                            abandon_bucket_mask: 0,
                        });
                }
            }
            _ => {}
        }
        let preview_image_changed = preview_image_identity_before != self.preview_image_identity();
        if preview_target_changed || preview_image_changed {
            cx.notify();
        }
    }

    pub(super) fn schedule_video_preview_cycle(&mut self, cx: &mut Context<Self>) {
        let Some(cycle) = self.preview.video_cycle_candidate() else {
            return;
        };
        if !self
            .model
            .entries
            .iter()
            .any(|entry| matches!(entry, LibraryEntry::VideoFile(meta) if meta.id == cycle.book_id))
        {
            return;
        }
        if !self.preview.begin_video_cycle(&cycle) {
            return;
        }
        let delay = cycle.deadline.saturating_duration_since(Instant::now());
        cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(delay).await;
            let _ = weak.update(cx, |this, cx| {
                if let Some(scene_percent) = this
                    .preview
                    .complete_video_cycle_tick(&cycle, Instant::now())
                {
                    this.request_video_preview_scene(scene_percent);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn request_video_preview_scene(&mut self, scene_percent: u8) {
        if !self.preview.begin_video_scene_request(scene_percent) {
            return;
        }

        self.thumb_worker
            .request_video_preview_scene(self.preview.session, scene_percent);
    }

    pub(super) fn restart_video_preview_for_current_target(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.preview.target.clone() else {
            return;
        };
        let entry = self
            .model
            .entries
            .iter()
            .find(|entry| preview_id(entry).as_ref() == Some(&id))
            .cloned();
        if let Some(entry) = entry {
            self.start_preview(entry, cx);
        } else {
            self.stop_preview(cx);
        }
    }

    pub(super) fn request_cover(&mut self, entry: &LibraryEntry) -> Option<Arc<RenderImage>> {
        let id = match entry {
            LibraryEntry::VideoFile(meta) => meta.id.clone(),
            _ => entry.thumb_id()?,
        };
        if self.preview.target.as_ref() == Some(&id)
            && let Some((_, image)) = &self.preview.image
        {
            return Some(image.clone());
        }
        if let Some(thumb) = self.thumbnail_store.thumbnail_image(&id) {
            return Some(thumb);
        }
        if matches!(entry, LibraryEntry::Folder(_)) || self.thumbnail_store.is_failed(&id) {
            return None;
        }
        if !matches!(entry, LibraryEntry::VideoFile(_)) {
            return None;
        }
        if !self.thumbnail_store.mark_loading(&id) {
            return None;
        }
        let Some((path, expected_size, expected_modified)) = self.source_revision_for_entry(entry)
        else {
            self.thumbnail_store.clear_loading(&id);
            return None;
        };
        let request_generation = self.thumb_worker.current_generation();
        self.thumb_worker.request_video(VideoThumbTask {
            book_id: id.clone(),
            path,
            target_width: AppSettings::storage_width(),
            expected_size,
            expected_modified,
            book_artifact_generation: 0,
        });
        self.thumbnail_store
            .set_video_request(id, (expected_size, expected_modified, request_generation));
        None
    }

    pub(super) fn cover_image(&self, entry: &LibraryEntry) -> Option<Arc<RenderImage>> {
        let id = match entry {
            LibraryEntry::VideoFile(meta) => meta.id.clone(),
            _ => entry.thumb_id()?,
        };
        if self.preview.target.as_ref() == Some(&id)
            && let Some((_, image)) = &self.preview.image
        {
            return Some(image.clone());
        }
        self.thumbnail_store.thumbnail_image(&id)
    }

    pub(super) fn cached_card_page_map_failed(&self, entry: &LibraryEntry) -> bool {
        let LibraryEntry::Archive(book) = entry else {
            return false;
        };
        let Some(snapshot) = self.model.source_snapshots.get(&book.id) else {
            return false;
        };
        let revision = SourceRevision::from_file_state(snapshot.size, snapshot.modified);
        self.page_map_failure_cache
            .get(&book.id)
            .filter(|(cached_revision, _)| *cached_revision == revision)
            .is_some_and(|(_, failed)| *failed)
    }
}
