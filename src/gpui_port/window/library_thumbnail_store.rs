use super::*;

#[derive(Default)]
pub(super) struct LibraryThumbnailStore {
    thumbnails: HashMap<BookId, Arc<RenderImage>>,
    ready_thumbnails: HashSet<BookId>,
    thumbnail_costs: HashMap<BookId, usize>,
    pending_thumbnail_image_drops: Vec<Arc<RenderImage>>,
    thumbnail_drop_retry_task: Option<gpui_kit::Task<()>>,
    thumbnail_drop_retry_attempts: usize,
    thumbnail_cache_revision: u64,
    thumbnail_state_revision: u64,
    last_thumbnail_keep_plan: Option<ThumbnailKeepPlanKey>,
    force_reload_thumbnails: HashSet<BookId>,
    loading_thumbnails: HashSet<BookId>,
    video_thumbnail_requests: HashMap<BookId, VideoThumbnailRequest>,
    failed_thumbnails: HashSet<BookId>,
    history_thumbnails: HashMap<String, Arc<RenderImage>>,
    history_image_revision: u64,
    checked_history_thumbnails: HashSet<String>,
    history_thumbnail_retries: HashMap<String, (u8, Instant)>,
    history_thumbnail_generations: HashMap<String, u64>,
    visible_artifact_ids: HashSet<BookId>,
    prefetch_artifact_ids: HashSet<BookId>,
    last_display_task_keys: Vec<DisplayThumbTaskKey>,
    outstanding_display_task_keys: HashSet<ThumbTaskKey>,
    stale_display_task_keys: HashMap<BookId, DisplayThumbTaskKey>,
    background_thumbnail_jobs_revision: u64,
    last_background_thumbnail_jobs_key: Option<BackgroundThumbnailJobsKey>,
    background_job_full_cursor: Option<usize>,
    background_job_full_entries_revision: Option<u64>,
    background_job_pending_books: VecDeque<BookId>,
    background_job_pending_book_set: HashSet<BookId>,
    background_job_preparation_running: bool,
    background_job_preparation_task: Option<gpui_kit::Task<()>>,
}

impl LibraryThumbnailStore {
    pub(super) fn mark_loading(&mut self, id: &BookId) -> bool {
        self.loading_thumbnails.insert(id.clone())
    }

    pub(super) fn clear_loading(&mut self, id: &BookId) -> bool {
        self.loading_thumbnails.remove(id)
    }

    pub(super) fn mark_ready(&mut self, id: &BookId) {
        self.ready_thumbnails.insert(id.clone());
    }

    pub(super) fn clear_ready(&mut self, id: &BookId) {
        self.ready_thumbnails.remove(id);
    }

    pub(super) fn set_failed(&mut self, id: &BookId, failed: bool) {
        let was_failed = self.failed_thumbnails.contains(id);
        if failed {
            self.ready_thumbnails.remove(id);
            self.failed_thumbnails.insert(id.clone());
        } else {
            self.failed_thumbnails.remove(id);
        }
        if was_failed != failed {
            self.thumbnail_state_revision = self.thumbnail_state_revision.wrapping_add(1);
        }
    }

    pub(super) fn clear_failed(&mut self) -> bool {
        if self.failed_thumbnails.is_empty() {
            return false;
        }
        self.failed_thumbnails.clear();
        self.thumbnail_state_revision = self.thumbnail_state_revision.wrapping_add(1);
        true
    }

    pub(super) fn display_state_revision(&self) -> u64 {
        self.thumbnail_state_revision
    }

    pub(super) fn is_failed(&self, id: &BookId) -> bool {
        self.failed_thumbnails.contains(id)
    }

    pub(super) fn is_ready_and_not_failed(&self, id: &BookId) -> bool {
        self.ready_thumbnails.contains(id) && !self.failed_thumbnails.contains(id)
    }

    pub(super) fn has_thumbnail(&self, id: &BookId) -> bool {
        self.thumbnails.contains_key(id)
    }

    pub(super) fn thumbnail_image(&self, id: &BookId) -> Option<Arc<RenderImage>> {
        self.thumbnails.get(id).cloned()
    }

    pub(super) fn thumbnail_cache_revision(&self) -> u64 {
        self.thumbnail_cache_revision
    }

    pub(super) fn bump_thumbnail_cache_revision(&mut self) {
        self.thumbnail_cache_revision = self.thumbnail_cache_revision.wrapping_add(1);
        self.last_thumbnail_keep_plan = None;
    }

    pub(super) fn has_thumbnail_load_in_flight(&self, id: &BookId) -> bool {
        self.loading_thumbnails.contains(id)
    }

    pub(super) fn force_reload_enabled(&self, id: &BookId) -> bool {
        self.force_reload_thumbnails.contains(id)
    }

    pub(super) fn retain_force_reload_for_existing_sources(
        &mut self,
        mut source_exists: impl FnMut(&BookId) -> bool,
    ) {
        self.force_reload_thumbnails.retain(|id| source_exists(id));
    }

    pub(super) fn clone_visible_artifact_ids(&self) -> HashSet<BookId> {
        self.visible_artifact_ids.clone()
    }

    pub(super) fn clone_prefetch_artifact_ids(&self) -> HashSet<BookId> {
        self.prefetch_artifact_ids.clone()
    }

    pub(super) fn pending_image_drop_count(&self) -> usize {
        self.pending_thumbnail_image_drops.len()
    }

    pub(super) fn drop_retry_is_scheduled(&self) -> bool {
        self.thumbnail_drop_retry_task.is_some()
    }

    pub(super) fn drop_retry_delay_index(&self, retry_delay_count: usize) -> usize {
        self.thumbnail_drop_retry_attempts
            .min(retry_delay_count.saturating_sub(1))
    }

    pub(super) fn set_drop_retry_task(&mut self, task: gpui_kit::Task<()>) {
        self.thumbnail_drop_retry_task = Some(task);
    }

    pub(super) fn take_drop_retry_task(&mut self) {
        self.thumbnail_drop_retry_task.take();
    }

    pub(super) fn advance_drop_retry_attempt(&mut self, retry_delay_count: usize) {
        self.thumbnail_drop_retry_attempts = self
            .thumbnail_drop_retry_attempts
            .saturating_add(1)
            .min(retry_delay_count.saturating_sub(1));
    }

    pub(super) fn clear_drop_retry_state(&mut self) {
        self.pending_thumbnail_image_drops.clear();
        self.thumbnail_drop_retry_task.take();
        self.thumbnail_drop_retry_attempts = 0;
    }

    pub(super) fn invalidate_keep_plan(&mut self) {
        self.last_thumbnail_keep_plan = None;
    }

    pub(super) fn set_force_reload(&mut self, id: BookId, enabled: bool) {
        if enabled {
            self.force_reload_thumbnails.insert(id);
        } else {
            self.force_reload_thumbnails.remove(&id);
        }
    }

    pub(super) fn video_request(&self, id: &BookId) -> Option<VideoThumbnailRequest> {
        self.video_thumbnail_requests.get(id).copied()
    }

    pub(super) fn set_video_request(&mut self, id: BookId, request: VideoThumbnailRequest) {
        self.video_thumbnail_requests.insert(id, request);
    }

    pub(super) fn clear_video_request(&mut self, id: &BookId) -> Option<VideoThumbnailRequest> {
        self.video_thumbnail_requests.remove(id)
    }

    pub(super) fn clear_transient_thumbnail_requests(&mut self) {
        self.loading_thumbnails.clear();
        self.video_thumbnail_requests.clear();
    }

    pub(super) fn clear_force_reload_requests(&mut self) {
        self.force_reload_thumbnails.clear();
    }

    pub(super) fn is_current_display_request(&self, request_key: &ThumbTaskKey) -> bool {
        self.last_display_task_keys.iter().any(|key| {
            key.book_id == request_key.book_id
                && key.path == request_key.path.as_ref()
                && key.cover_setting == request_key.cover_setting
                && key.expected_size == request_key.expected_size
                && key.expected_modified == request_key.expected_modified
                && key.target_width == request_key.target_width
                && key.bypass_cache == request_key.bypass_cache
        })
    }

    pub(super) fn current_display_demand_for_request(
        &self,
        request_key: &ThumbTaskKey,
    ) -> Option<bool> {
        let mut same_book = false;
        for key in &self.last_display_task_keys {
            if key.book_id != request_key.book_id {
                continue;
            }
            same_book = true;
            if key.path == request_key.path.as_ref()
                && key.cover_setting == request_key.cover_setting
                && key.expected_size == request_key.expected_size
                && key.expected_modified == request_key.expected_modified
                && key.target_width == request_key.target_width
                && key.bypass_cache == request_key.bypass_cache
            {
                return Some(true);
            }
        }
        same_book.then_some(false)
    }

    pub(super) fn is_visible_artifact(&self, id: &BookId) -> bool {
        self.visible_artifact_ids.contains(id)
    }

    pub(super) fn is_prefetch_artifact(&self, id: &BookId) -> bool {
        self.prefetch_artifact_ids.contains(id)
    }

    pub(super) fn begin_display_demand(&mut self, keys: Vec<DisplayThumbTaskKey>) -> Vec<BookId> {
        if keys == self.last_display_task_keys {
            return Vec::new();
        }
        let next_ids: HashSet<BookId> = keys.iter().map(|key| key.book_id.clone()).collect();
        let removed = self
            .last_display_task_keys
            .iter()
            .filter(|key| !next_ids.contains(&key.book_id))
            .map(|key| key.book_id.clone())
            .collect();
        self.last_display_task_keys = keys;
        removed
    }

    pub(super) fn clear_display_demand(&mut self) {
        self.last_display_task_keys.clear();
    }

    pub(super) fn remove_display_demand_for(&mut self, id: &BookId) {
        self.last_display_task_keys
            .retain(|task| &task.book_id != id);
    }

    pub(super) fn clear_visible_artifacts(&mut self) -> bool {
        if self.visible_artifact_ids.is_empty() {
            return false;
        }
        self.visible_artifact_ids.clear();
        true
    }

    pub(super) fn clear_prefetch_artifacts(&mut self) -> bool {
        if self.prefetch_artifact_ids.is_empty() {
            return false;
        }
        self.prefetch_artifact_ids.clear();
        true
    }

    pub(super) fn remove_visible_artifact(&mut self, id: &BookId) -> bool {
        self.visible_artifact_ids.remove(id)
    }

    pub(super) fn remove_prefetch_artifact(&mut self, id: &BookId) -> bool {
        self.prefetch_artifact_ids.remove(id)
    }

    pub(super) fn replace_visible_artifacts(&mut self, ids: HashSet<BookId>) -> bool {
        if self.visible_artifact_ids == ids {
            return false;
        }
        self.visible_artifact_ids = ids;
        true
    }

    pub(super) fn replace_prefetch_artifacts(&mut self, ids: HashSet<BookId>) -> bool {
        if self.prefetch_artifact_ids == ids {
            return false;
        }
        self.prefetch_artifact_ids = ids;
        true
    }

    pub(super) fn begin_background_job_rebuild(
        &mut self,
        key: BackgroundThumbnailJobsKey,
    ) -> Option<u64> {
        if self.last_background_thumbnail_jobs_key == Some(key) {
            return None;
        }
        self.background_thumbnail_jobs_revision =
            self.background_thumbnail_jobs_revision.wrapping_add(1);
        self.last_background_thumbnail_jobs_key = Some(key);
        self.background_job_full_cursor = Some(0);
        self.background_job_full_entries_revision = Some(key.entries_revision);
        self.background_job_pending_books.clear();
        self.background_job_pending_book_set.clear();
        Some(self.background_thumbnail_jobs_revision)
    }

    pub(super) fn cancel_background_job_preparation(&mut self) -> u64 {
        self.background_thumbnail_jobs_revision =
            self.background_thumbnail_jobs_revision.wrapping_add(1);
        self.last_background_thumbnail_jobs_key = None;
        self.background_job_full_cursor = None;
        self.background_job_full_entries_revision = None;
        self.background_job_pending_books.clear();
        self.background_job_pending_book_set.clear();
        self.background_thumbnail_jobs_revision
    }

    pub(super) fn background_jobs_plan_revision(&self) -> u64 {
        self.background_thumbnail_jobs_revision
    }

    pub(super) fn queue_background_book_update(&mut self, id: BookId) {
        if self.background_job_pending_book_set.insert(id.clone()) {
            self.background_job_pending_books.push_back(id);
        }
    }

    pub(super) fn take_background_book_update(&mut self) -> Option<BookId> {
        let id = self.background_job_pending_books.pop_front()?;
        self.background_job_pending_book_set.remove(&id);
        Some(id)
    }

    pub(super) fn background_book_update_is_pending(&self, id: &BookId) -> bool {
        self.background_job_pending_book_set.contains(id)
    }

    pub(super) fn background_full_rebuild_cursor(
        &mut self,
        entries_revision: u64,
    ) -> Option<usize> {
        let cursor = self.background_job_full_cursor?;
        if self.background_job_full_entries_revision != Some(entries_revision) {
            self.background_job_full_entries_revision = Some(entries_revision);
            self.background_job_full_cursor = Some(0);
            return Some(0);
        }
        Some(cursor)
    }

    pub(super) fn advance_background_full_rebuild_cursor(&mut self, next: usize) {
        self.background_job_full_cursor = Some(next);
    }

    pub(super) fn finish_background_full_rebuild(&mut self) {
        self.background_job_full_cursor = None;
        self.background_job_full_entries_revision = None;
    }

    pub(super) fn has_background_job_preparation_work(&self) -> bool {
        self.background_job_full_cursor.is_some() || !self.background_job_pending_books.is_empty()
    }

    pub(super) fn try_start_background_job_preparation(&mut self) -> bool {
        if self.background_job_preparation_running {
            return false;
        }
        self.background_job_preparation_running = true;
        true
    }

    pub(super) fn finish_background_job_preparation(&mut self) {
        self.background_job_preparation_running = false;
    }

    pub(super) fn set_background_job_preparation_task(&mut self, task: gpui_kit::Task<()>) {
        self.background_job_preparation_task = Some(task);
    }

    pub(super) fn take_background_job_preparation_task(&mut self) {
        self.background_job_preparation_task.take();
    }

    pub(super) fn reopen_abandoned_display_request(
        &mut self,
        key: &ThumbTaskKey,
        worker: &ThumbWorker,
    ) {
        if self.outstanding_display_task_keys.contains(key) && !worker.is_display_request_owned(key)
        {
            self.outstanding_display_task_keys.remove(key);
        }
    }

    pub(super) fn display_request_is_stale(&self, id: &BookId, key: &DisplayThumbTaskKey) -> bool {
        self.stale_display_task_keys.get(id) == Some(key)
    }

    pub(super) fn mark_display_request_stale(&mut self, id: BookId, key: DisplayThumbTaskKey) {
        self.stale_display_task_keys.insert(id, key);
    }

    pub(super) fn clear_display_request_stale(&mut self, id: &BookId) {
        self.stale_display_task_keys.remove(id);
    }

    pub(super) fn mark_display_request_loading(
        &mut self,
        id: &BookId,
        key: &DisplayThumbTaskKey,
    ) -> bool {
        if self.display_request_is_stale(id, key) {
            self.clear_loading(id);
            return false;
        }
        self.clear_display_request_stale(id);
        self.mark_loading(id);
        true
    }

    pub(super) fn acknowledge_display_result(&mut self, key: &ThumbTaskKey) {
        self.outstanding_display_task_keys.remove(key);
    }

    pub(super) fn reconcile_outstanding_display_requests(
        &mut self,
        current: &HashSet<ThumbTaskKey>,
        worker: &ThumbWorker,
    ) {
        self.outstanding_display_task_keys
            .extend(current.iter().cloned());
        self.outstanding_display_task_keys
            .retain(|key| current.contains(key) || worker.is_display_request_owned(key));
    }

    pub(super) fn queue_image_drop(&mut self, image: Arc<RenderImage>) -> bool {
        if self
            .pending_thumbnail_image_drops
            .iter()
            .any(|pending| pending.id == image.id)
        {
            return false;
        }
        if self.pending_thumbnail_image_drops.is_empty() {
            self.thumbnail_drop_retry_attempts = 0;
        }
        self.pending_thumbnail_image_drops.push(image);
        true
    }

    pub(super) fn take_pending_image_drops(&mut self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut self.pending_thumbnail_image_drops)
    }

    pub(super) fn retry_pending_image_drops(&mut self, pending: Vec<Arc<RenderImage>>) -> bool {
        self.pending_thumbnail_image_drops = pending;
        if self.pending_thumbnail_image_drops.is_empty() {
            self.thumbnail_drop_retry_attempts = 0;
            self.thumbnail_drop_retry_task.take();
            false
        } else {
            true
        }
    }

    pub(super) fn cache_history_image(
        &mut self,
        key: String,
        image: Arc<RenderImage>,
    ) -> Option<Arc<RenderImage>> {
        let changed = self
            .history_thumbnails
            .get(&key)
            .is_none_or(|current| !Arc::ptr_eq(current, &image));
        let replaced = self.history_thumbnails.insert(key, image);
        if changed {
            self.history_image_revision = self.history_image_revision.wrapping_add(1);
        }
        replaced
    }

    pub(super) fn history_image(&self, key: &str) -> Option<Arc<RenderImage>> {
        self.history_thumbnails.get(key).cloned()
    }

    pub(super) fn history_image_revision(&self) -> u64 {
        self.history_image_revision
    }

    pub(super) fn begin_history_thumbnail_load(
        &mut self,
        key: &str,
        normalized_path: &str,
        now: Instant,
    ) -> Option<(u8, u64)> {
        let attempt =
            if let Some((attempt, retry_at)) = self.history_thumbnail_retries.get(key).copied() {
                if retry_at > now {
                    return None;
                }
                if attempt >= HISTORY_THUMBNAIL_MAX_ATTEMPTS {
                    self.history_thumbnail_retries.remove(key);
                    return None;
                }
                self.checked_history_thumbnails.remove(key);
                attempt.saturating_add(1)
            } else {
                1
            };
        if !self.checked_history_thumbnails.insert(key.to_owned()) {
            return None;
        }
        let generation = *self
            .history_thumbnail_generations
            .entry(normalized_path.to_owned())
            .or_default();
        Some((attempt, generation))
    }

    pub(super) fn history_thumbnail_generation_is_current(
        &self,
        path: &str,
        generation: u64,
    ) -> bool {
        self.history_thumbnail_generations
            .get(path)
            .copied()
            .unwrap_or_default()
            == generation
    }

    pub(super) fn record_history_thumbnail_success(&mut self, key: &str) {
        self.history_thumbnail_retries.remove(key);
    }

    pub(super) fn record_history_thumbnail_failure(
        &mut self,
        key: &str,
        attempt: u8,
    ) -> Option<Instant> {
        if attempt >= HISTORY_THUMBNAIL_MAX_ATTEMPTS {
            self.history_thumbnail_retries.remove(key);
            self.checked_history_thumbnails.remove(key);
            return None;
        }
        let delay = match attempt {
            1 => Duration::from_millis(700),
            _ => Duration::from_secs(2),
        };
        let retry_at = Instant::now() + delay;
        self.history_thumbnail_retries
            .insert(key.to_owned(), (attempt, retry_at));
        Some(retry_at)
    }

    pub(super) fn history_thumbnail_retry_is_due(
        &mut self,
        key: &str,
        path: &str,
        generation: u64,
        retry_at: Instant,
    ) -> bool {
        let retry_is_current = self
            .history_thumbnail_retries
            .get(key)
            .is_some_and(|(_, current_retry_at)| *current_retry_at == retry_at);
        if !self.history_thumbnail_generation_is_current(path, generation) || !retry_is_current {
            return false;
        }
        self.checked_history_thumbnails.remove(key);
        true
    }

    pub(super) fn retain_history_images(
        &mut self,
        mut keep: impl FnMut(&str) -> bool,
    ) -> Vec<Arc<RenderImage>> {
        let mut retained = HashMap::with_capacity(self.history_thumbnails.len());
        let mut removed = Vec::new();
        for (key, image) in self.history_thumbnails.drain() {
            if keep(&key) {
                retained.insert(key, image);
            } else {
                removed.push(image);
            }
        }
        self.history_thumbnails = retained;
        if !removed.is_empty() {
            self.history_image_revision = self.history_image_revision.wrapping_add(1);
        }
        removed
    }

    pub(super) fn invalidate_history_images(&mut self) -> Vec<Arc<RenderImage>> {
        for generation in self.history_thumbnail_generations.values_mut() {
            *generation = generation.wrapping_add(1);
        }
        self.checked_history_thumbnails.clear();
        self.history_thumbnail_retries.clear();
        let removed = self
            .history_thumbnails
            .drain()
            .map(|(_, image)| image)
            .collect::<Vec<_>>();
        if !removed.is_empty() {
            self.history_image_revision = self.history_image_revision.wrapping_add(1);
        }
        removed
    }

    pub(super) fn rekey_history_path_state(
        &mut self,
        old_normalized: &str,
        new_normalized: &str,
    ) -> Vec<Arc<RenderImage>> {
        let old_prefix = format!("{old_normalized}:");
        let new_prefix = format!("{new_normalized}:");
        let mut updated_images = HashMap::with_capacity(self.history_thumbnails.len());
        let mut retired = Vec::new();
        let mut image_map_changed = false;
        for (key, image) in std::mem::take(&mut self.history_thumbnails) {
            let updated_key = if let Some(suffix) = key.strip_prefix(&old_prefix) {
                image_map_changed = true;
                format!("{new_prefix}{suffix}")
            } else {
                key
            };
            if let Some(replaced) = updated_images.insert(updated_key, image) {
                image_map_changed = true;
                retired.push(replaced);
            }
        }
        self.history_thumbnails = updated_images;
        if image_map_changed {
            self.history_image_revision = self.history_image_revision.wrapping_add(1);
        }
        self.checked_history_thumbnails = std::mem::take(&mut self.checked_history_thumbnails)
            .into_iter()
            .map(|key| {
                key.strip_prefix(&old_prefix)
                    .map(|suffix| format!("{new_prefix}{suffix}"))
                    .unwrap_or(key)
            })
            .collect();
        self.history_thumbnail_retries = std::mem::take(&mut self.history_thumbnail_retries)
            .into_iter()
            .map(|(key, retry)| {
                let key = key
                    .strip_prefix(&old_prefix)
                    .map(|suffix| format!("{new_prefix}{suffix}"))
                    .unwrap_or(key);
                (key, retry)
            })
            .collect();
        self.bump_history_path_generation(old_normalized);
        self.bump_history_path_generation(new_normalized);
        retired
    }

    pub(super) fn retain_history_load_state(&mut self, mut keep: impl FnMut(&str) -> bool) {
        self.checked_history_thumbnails.retain(|key| keep(key));
        self.history_thumbnail_retries.retain(|key, _| keep(key));
    }

    pub(super) fn clear_history_load_state(&mut self) {
        self.checked_history_thumbnails.clear();
        self.history_thumbnail_retries.clear();
    }

    pub(super) fn bump_history_path_generation(&mut self, path: &str) {
        let generation = self
            .history_thumbnail_generations
            .entry(path.to_owned())
            .or_default();
        *generation = generation.wrapping_add(1);
    }

    pub(super) fn bump_history_generations_matching(&mut self, mut keep: impl FnMut(&str) -> bool) {
        for (path, generation) in &mut self.history_thumbnail_generations {
            if keep(path) {
                *generation = generation.wrapping_add(1);
            }
        }
    }

    pub(super) fn clear_thumbnail_images(&mut self) -> Vec<Arc<RenderImage>> {
        self.thumbnail_cache_revision = self.thumbnail_cache_revision.wrapping_add(1);
        self.last_thumbnail_keep_plan = None;
        self.ready_thumbnails.clear();
        self.thumbnail_costs.clear();
        self.thumbnails.drain().map(|(_, image)| image).collect()
    }

    pub(super) fn remove_thumbnail_image(
        &mut self,
        id: &BookId,
    ) -> (Option<Arc<RenderImage>>, bool) {
        let image = self.thumbnails.remove(id);
        let had_cost = self.thumbnail_costs.remove(id).is_some();
        if image.is_some() || had_cost {
            self.thumbnail_cache_revision = self.thumbnail_cache_revision.wrapping_add(1);
            self.last_thumbnail_keep_plan = None;
        }
        (image, had_cost)
    }

    pub(super) fn insert_thumbnail_image(
        &mut self,
        id: BookId,
        image: Arc<RenderImage>,
        byte_cost: usize,
    ) {
        self.thumbnail_costs.insert(id.clone(), byte_cost.max(1));
        self.thumbnails.insert(id, image);
        self.thumbnail_cache_revision = self.thumbnail_cache_revision.wrapping_add(1);
        self.last_thumbnail_keep_plan = None;
    }

    pub(super) fn keep_thumbnail_ids(
        &mut self,
        key: ThumbnailKeepPlanKey,
        requested_range: std::ops::RangeInclusive<usize>,
        visible_range: std::ops::RangeInclusive<usize>,
        visible_entries: Vec<(BookId, usize)>,
        resident_candidates: Vec<(usize, BookId, usize)>,
        cache_budget: usize,
    ) -> Option<Vec<BookId>> {
        if self.last_thumbnail_keep_plan == Some(key) {
            return None;
        }
        let keep_ids = Self::keep_ids_for_ranges(
            requested_range,
            visible_range,
            visible_entries,
            resident_candidates,
            cache_budget,
        );
        let evicted = self
            .thumbnails
            .keys()
            .filter(|id| !keep_ids.contains(*id))
            .cloned()
            .collect::<Vec<_>>();
        Some(evicted)
    }

    pub(super) fn retain_balanced_candidates(
        before: Vec<(usize, BookId, usize)>,
        after: Vec<(usize, BookId, usize)>,
        remaining_budget: &mut usize,
        keep_ids: &mut HashSet<BookId>,
    ) {
        let mut before = before.into_iter();
        let mut after = after.into_iter();
        let mut prefer_before = true;
        loop {
            let candidate = if prefer_before {
                before.next().or_else(|| after.next())
            } else {
                after.next().or_else(|| before.next())
            };
            let Some((_, id, estimated_bytes)) = candidate else {
                break;
            };
            if estimated_bytes <= *remaining_budget {
                keep_ids.insert(id);
                *remaining_budget = remaining_budget.saturating_sub(estimated_bytes);
            }
            prefer_before = !prefer_before;
        }
    }

    pub(super) fn keep_ids_for_ranges(
        requested_range: std::ops::RangeInclusive<usize>,
        visible_range: std::ops::RangeInclusive<usize>,
        visible_entries: Vec<(BookId, usize)>,
        resident_candidates: Vec<(usize, BookId, usize)>,
        cache_budget: usize,
    ) -> HashSet<BookId> {
        let visible_start = *visible_range.start();
        let visible_end = *visible_range.end();
        let requested_start = *requested_range.start();
        let requested_end = *requested_range.end();
        let mut keep_ids = HashSet::new();
        let visible_bytes = visible_entries
            .into_iter()
            .fold(0usize, |bytes, (id, cost)| {
                keep_ids.insert(id);
                bytes.saturating_add(cost)
            });

        let mut remaining_budget = cache_budget.saturating_sub(visible_bytes);
        let mut prefetch_before = Vec::new();
        let mut prefetch_after = Vec::new();
        let mut outside_before = Vec::new();
        let mut outside_after = Vec::new();
        for (index, id, bytes) in resident_candidates {
            if (visible_start..=visible_end).contains(&index) {
                continue;
            }
            if index < visible_start {
                if (requested_start..=requested_end).contains(&index) {
                    prefetch_before.push((index, id, bytes));
                } else {
                    outside_before.push((index, id, bytes));
                }
            } else if (requested_start..=requested_end).contains(&index) {
                prefetch_after.push((index, id, bytes));
            } else {
                outside_after.push((index, id, bytes));
            }
        }
        prefetch_before.sort_unstable_by_key(|candidate| std::cmp::Reverse(candidate.0));
        prefetch_after.sort_unstable_by_key(|candidate| candidate.0);
        outside_before.sort_unstable_by_key(|candidate| std::cmp::Reverse(candidate.0));
        outside_after.sort_unstable_by_key(|candidate| candidate.0);
        Self::retain_balanced_candidates(
            prefetch_before,
            prefetch_after,
            &mut remaining_budget,
            &mut keep_ids,
        );
        Self::retain_balanced_candidates(
            outside_before,
            outside_after,
            &mut remaining_budget,
            &mut keep_ids,
        );
        keep_ids
    }

    pub(super) fn commit_thumbnail_keep_plan(&mut self, mut key: ThumbnailKeepPlanKey) {
        key.thumbnail_cache_revision = self.thumbnail_cache_revision;
        self.last_thumbnail_keep_plan = Some(key);
    }

    pub(super) fn plan_thumbnail_evictions(
        &mut self,
        key: ThumbnailKeepPlanKey,
        requested_range: std::ops::RangeInclusive<usize>,
        visible_range: std::ops::RangeInclusive<usize>,
        model: &LibraryModel,
        cache_budget: usize,
    ) -> Option<Vec<BookId>> {
        if self.last_thumbnail_keep_plan == Some(key) {
            return None;
        }
        let visible_entries = visible_range
            .clone()
            .filter_map(|index| {
                model
                    .visible_entry(index)
                    .and_then(library_thumbnail_cache_id)
                    .filter(|id| self.thumbnails.contains_key(id))
                    .map(|id| {
                        let bytes = self.thumbnail_costs.get(&id).copied().unwrap_or_default();
                        (id, bytes)
                    })
            })
            .collect::<Vec<_>>();
        let resident_candidates = self
            .thumbnails
            .keys()
            .filter_map(|id| {
                model.visible_index_for_selection(id).map(|index| {
                    let bytes = self.thumbnail_costs.get(id).copied().unwrap_or_default();
                    (index, id.clone(), bytes)
                })
            })
            .collect::<Vec<_>>();
        self.keep_thumbnail_ids(
            key,
            requested_range,
            visible_range,
            visible_entries,
            resident_candidates,
            cache_budget,
        )
    }
}
