use super::*;

impl LibraryWindow {
    fn ready_result_must_be_processed(
        &self,
        result: &ReadyThumb,
        request_key: &ThumbTaskKey,
    ) -> bool {
        let demand_is_current = self
            .current_visible_artifact_demand_key()
            .is_some_and(|current| {
                self.visible_artifact_demand_key
                    .is_some_and(|previous| previous.same_demand(current))
            });
        if self.visible_artifact_reconcile_scheduled || !demand_is_current {
            return true;
        }
        let id = &result.book_id;
        if self.thumbnail_store.is_visible_artifact(id) {
            return true;
        }
        if self.thumbnail_store.is_prefetch_artifact(id) {
            return true;
        }
        if self
            .thumbnail_store
            .current_display_demand_for_request(request_key)
            .is_some()
        {
            return true;
        }
        if result.generated {
            return true;
        }
        if self.thumbnail_store.is_failed(id) {
            return true;
        }
        if self.thumbnail_store.force_reload_enabled(id) {
            return true;
        }
        if self.thumbnail_store.video_request(id).is_some() {
            return true;
        }
        false
    }

    pub(super) fn collect_thumbnails(&mut self, cx: &mut Context<Self>) -> bool {
        let mut update = false;
        let mut worker_messages = 0;
        let mut image_results = 0;
        let mut generated_paths: Vec<(PathBuf, u64, Option<SystemTime>)> = Vec::new();
        while worker_messages < MAX_WORKER_MESSAGES_PER_UPDATE
            && image_results < MAX_THUMB_IMAGE_RESULTS_PER_UPDATE
        {
            let Some(msg) = self.thumb_worker.try_recv() else {
                break;
            };
            worker_messages += 1;
            if msg.counts_toward_thumb_result_budget() {
                image_results += 1;
            }
            let display_result_key = msg.display_request_key();
            let mut display_result_ack = display_result_key.clone().map(|request_key| {
                self.thumbnail_store
                    .acknowledge_display_result(&request_key);
                DisplayResultAckGuard {
                    worker: Arc::clone(&self.thumb_worker),
                    request_key,
                }
            });
            match msg {
                message @ WorkerMsg::ThumbnailGenerated { .. } => {
                    self.handle_thumbnail_generated(message, &mut generated_paths)
                }
                WorkerMsg::ReadyWithGeneration {
                    ready: result,
                    task_generation,
                    request_key,
                } => {
                    let mut must_process =
                        self.ready_result_must_be_processed(&result, &request_key);
                    if !must_process {
                        // ACK the result before checking ownership: until this guard is
                        // released, display_result_pending itself makes the request
                        // appear owned. ACK also removes mailbox pending/dispatch ownership;
                        // the flight check protects the interval before TaskFlightGuard release.
                        drop(display_result_ack.take());
                        if self.thumb_worker.is_display_request_in_flight(&request_key) {
                            must_process = true;
                        }
                    }
                    if !must_process {
                        self.thumbnail_store.clear_loading(&result.book_id);
                        drop(result);
                        drop(display_result_ack.take());
                        continue;
                    }
                    let should_continue = self.handle_ready_with_generation(
                        result,
                        task_generation,
                        request_key,
                        &mut update,
                        &mut generated_paths,
                        cx,
                    );
                    if should_continue {
                        continue;
                    }
                }
                WorkerMsg::VideoReady(video) => {
                    if self.handle_video_ready(video, &mut update, cx) {
                        continue;
                    }
                }
                WorkerMsg::VideoStale {
                    book_id,
                    expected_size,
                    expected_modified,
                    generation,
                } => {
                    let request_cleared = self.clear_video_thumbnail_request(
                        &book_id,
                        (expected_size, expected_modified, generation),
                    );
                    if request_cleared {
                        update |= self.thumb_worker.is_artifact_visible(&book_id);
                    }
                }
                WorkerMsg::VideoPreviewReady(result) => {
                    self.handle_video_preview_ready(result, &mut update, cx)
                }
                WorkerMsg::VideoPreviewFailed(result) | WorkerMsg::VideoPreviewStale(result) => {
                    self.handle_video_preview_failure(result, &mut update, cx)
                }
                WorkerMsg::AnimatedPreviewReady(result) => {
                    self.handle_animated_preview_ready(result, &mut update, cx)
                }
                WorkerMsg::StaticPreviewReady(result) => {
                    self.handle_static_preview_ready(result, &mut update, cx)
                }
                WorkerMsg::StaticPreviewFailed(result) | WorkerMsg::StaticPreviewStale(result) => {
                    self.handle_static_preview_failure(result, &mut update, cx)
                }
                WorkerMsg::AnimatedPreviewFailed(result)
                | WorkerMsg::AnimatedPreviewStale(result) => {
                    self.handle_animated_preview_failure(result, &mut update, cx)
                }
                WorkerMsg::AnimatedPreviewUnavailable(result) => {
                    self.handle_animated_preview_unavailable(result, &mut update, cx)
                }
                WorkerMsg::DisplayStale {
                    book_id,
                    path,
                    expected_size,
                    expected_modified,
                    task_generation,
                    book_artifact_generation,
                    thumbnail_generation,
                    source_revision_matches,
                    ..
                } => {
                    let demand_is_current = display_result_key
                        .as_ref()
                        .is_some_and(|request_key| self.is_current_display_request(request_key));
                    if demand_is_current {
                        let generations_are_current = self.thumb_worker.current_generation()
                            == task_generation
                            && self
                                .thumb_worker
                                .is_book_artifact_current(&book_id, book_artifact_generation)
                            && self
                                .thumb_worker
                                .is_thumbnail_current(&book_id, thumbnail_generation);
                        if generations_are_current
                            && (!source_revision_matches
                                || !self.source_matches_revision(
                                    &book_id,
                                    path.as_ref(),
                                    expected_size,
                                    expected_modified,
                                ))
                        {
                            self.thumbnail_store.clear_loading(&book_id);
                            if let Some(request_key) = display_result_key.as_ref() {
                                self.thumbnail_store.mark_display_request_stale(
                                    book_id.clone(),
                                    DisplayThumbTaskKey::from_request_key(request_key),
                                );
                            }
                        }
                        // A generation-stale result unlocks only this old exact key;
                        // the visible semantic demand is reconciled with fresh
                        // generations. A source-stale key is held until its source
                        // revision or another request-key component changes.
                        update = true;
                    }
                }
                WorkerMsg::FailedWithRevision {
                    book_id,
                    task_generation,
                    expected_size,
                    expected_modified,
                    book_artifact_generation,
                    thumbnail_generation,
                    ..
                }
                | WorkerMsg::FailedPermanentWithRevision {
                    book_id,
                    task_generation,
                    expected_size,
                    expected_modified,
                    book_artifact_generation,
                    thumbnail_generation,
                    ..
                } => {
                    let has_video_request = self.thumbnail_store.video_request(&book_id).is_some();
                    let is_video = has_video_request
                        || self
                            .model
                            .entry_for_selection(&book_id)
                            .is_some_and(|entry| matches!(entry, LibraryEntry::VideoFile(_)));
                    let request_matches = !is_video
                        || self
                            .thumbnail_store
                            .video_request(&book_id)
                            .is_none_or(|request| {
                                request.0 == expected_size
                                    && request.1 == expected_modified
                                    && request.2 == self.thumb_worker.current_generation()
                            });
                    let is_registered = self.model.source_snapshots.contains_key(&book_id);
                    let result_is_current = self.thumb_worker.current_generation()
                        == task_generation
                        && self
                            .thumb_worker
                            .is_book_artifact_current(&book_id, book_artifact_generation)
                        && self
                            .thumb_worker
                            .is_thumbnail_current(&book_id, thumbnail_generation)
                        && self
                            .model
                            .source_snapshots
                            .get(&book_id)
                            .is_some_and(|snapshot| {
                                self.source_matches_revision(
                                    &book_id,
                                    snapshot.path.as_ref(),
                                    expected_size,
                                    expected_modified,
                                )
                            })
                        && request_matches;
                    if result_is_current && is_registered {
                        let artifact_visible = self.thumb_worker.is_artifact_visible(&book_id);
                        self.thumbnail_store.clear_video_request(&book_id);
                        self.thumbnail_store.clear_loading(&book_id);
                        self.set_thumbnail_failure(&book_id, true);
                        self.remove_cached_thumbnail(&book_id, cx);
                        update |= artifact_visible;
                    } else {
                        if result_is_current {
                            self.thumbnail_store.clear_loading(&book_id);
                            if has_video_request && request_matches {
                                self.thumbnail_store.clear_video_request(&book_id);
                            }
                        }
                    }
                }
                // Revisionless internal failures and obsolete requests do not describe
                // the current artifact, so they must not mutate visible card state.
                WorkerMsg::Ready(_)
                | WorkerMsg::Failed(_)
                | WorkerMsg::FailedPermanent(_)
                | WorkerMsg::Stale(_) => {}
                WorkerMsg::PageMapStatus(status) => {
                    let artifact_visible = self.thumb_worker.is_artifact_visible(&status.book_id);
                    let changed = self.apply_page_map_status(status, cx);
                    update |= artifact_visible && changed;
                }
            }
            drop(display_result_ack);
        }
        if !generated_paths.is_empty() {
            self.reload_added_history_if_changed(cx);
            if self
                .added_history_store
                .record_generated_paths(generated_paths)
            {
                self.invalidate_added_history_cache();
                self.schedule_added_history_save(cx);
            }
            update |= self.model.session.left_pane_visible
                && self.model.session.left_pane_tab == LeftPaneTab::History
                && self.model.session.history_view == HistoryView::Added;
        }
        if update {
            cx.notify();
        }
        image_results == MAX_THUMB_IMAGE_RESULTS_PER_UPDATE
            || worker_messages == MAX_WORKER_MESSAGES_PER_UPDATE
    }
}
