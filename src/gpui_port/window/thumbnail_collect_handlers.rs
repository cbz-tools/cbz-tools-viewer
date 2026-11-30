use super::*;

impl LibraryWindow {
    pub(super) fn handle_thumbnail_generated(
        &mut self,
        message: WorkerMsg,
        generated_paths: &mut Vec<(PathBuf, u64, Option<SystemTime>)>,
    ) {
        let WorkerMsg::ThumbnailGenerated {
            book_id,
            task_generation,
            book_artifact_generation,
            thumbnail_generation,
            expected_size,
            expected_modified,
            ..
        } = message
        else {
            return;
        };
        let is_registered_thumbnail_entry = self.model.source_snapshots.contains_key(&book_id);
        if self.thumb_worker.current_generation() == task_generation
            && self
                .thumb_worker
                .is_book_artifact_current(&book_id, book_artifact_generation)
            && self
                .thumb_worker
                .is_thumbnail_current(&book_id, thumbnail_generation)
            && !self
                .model
                .entry_for_selection(&book_id)
                .is_some_and(|entry| matches!(entry, LibraryEntry::VideoFile(_)))
            && is_registered_thumbnail_entry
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
            && let Some(path) = self
                .model
                .source_snapshots
                .get(&book_id)
                .map(|snapshot| snapshot.path.to_path_buf())
        {
            generated_paths.push((path, expected_size, expected_modified));
        }
    }

    pub(super) fn handle_ready_with_generation(
        &mut self,
        result: ReadyThumb,
        task_generation: u64,
        request_key: ThumbTaskKey,
        update: &mut bool,
        generated_paths: &mut Vec<(PathBuf, u64, Option<SystemTime>)>,
        cx: &mut Context<Self>,
    ) -> bool {
        let artifact_visible = self.thumb_worker.is_artifact_visible(&result.book_id);
        let Some(snapshot) = self.model.source_snapshots.get(&result.book_id) else {
            return true;
        };
        let source_path = Arc::clone(&snapshot.path);
        let worker_generation_is_current =
            self.thumb_worker.current_generation() == task_generation;
        let artifact_generation_is_current = self
            .thumb_worker
            .is_book_artifact_current(&result.book_id, result.book_artifact_generation);
        let thumbnail_generation_is_current = self
            .thumb_worker
            .is_thumbnail_current(&result.book_id, result.thumbnail_generation);
        let source_is_current = self.source_matches_revision(
            &result.book_id,
            source_path.as_ref(),
            result.expected_size,
            result.expected_modified,
        );
        if !worker_generation_is_current
            || !artifact_generation_is_current
            || !thumbnail_generation_is_current
            || !source_is_current
        {
            let result_generations_are_current = worker_generation_is_current
                && artifact_generation_is_current
                && thumbnail_generation_is_current;
            if result_generations_are_current
                && !source_is_current
                && self.is_current_display_request(&request_key)
            {
                // ensuing normal draw reconciles the current source key.
                self.thumbnail_store.clear_loading(&result.book_id);
                self.thumbnail_store.mark_display_request_stale(
                    result.book_id.clone(),
                    DisplayThumbTaskKey::from_request_key(&request_key),
                );
                *update = true;
            }

            return true;
        }
        let is_video = self
            .model
            .entry_for_selection(&result.book_id)
            .is_some_and(|entry| matches!(entry, LibraryEntry::VideoFile(_)));
        if is_video {
            return true;
        }
        self.thumbnail_store.clear_loading(&result.book_id);
        let byte_cost = result.pixels.len();
        if let Ok(frame) = gpui_frame(
            DecodedImage {
                width: u32::from(result.width),
                height: u32::from(result.height),
                pixels: Self::take_bgra_pixels_for_upload(result.pixels),
            },
            0,
        ) {
            if !is_video {
                self.thumbnail_store
                    .set_force_reload(result.book_id.clone(), false);
            }
            self.thumbnail_store.mark_ready(&result.book_id);
            self.cache_thumbnail(
                result.book_id.clone(),
                Arc::new(RenderImage::new(vec![frame])),
                byte_cost,
                cx,
            );
            self.set_thumbnail_failure(&result.book_id, false);

            if result.generated && !is_video {
                generated_paths.push((
                    source_path.to_path_buf(),
                    result.expected_size,
                    result.expected_modified,
                ));
            }
        } else {
            self.set_thumbnail_failure(&result.book_id, true);
            self.remove_cached_thumbnail(&result.book_id, cx);
        }
        *update |= artifact_visible;
        false
    }

    pub(super) fn handle_video_ready(
        &mut self,
        video: VideoReady,
        update: &mut bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let result = video.ready;
        let artifact_visible = self.thumb_worker.is_artifact_visible(&result.book_id);
        let request = (
            video.expected_size,
            video.expected_modified,
            video.generation,
        );
        let request_matches = self.thumbnail_store.video_request(&result.book_id) == Some(request);
        let Some(snapshot) = self.model.source_snapshots.get(&result.book_id) else {
            if self.clear_video_thumbnail_request(&result.book_id, request) {
                *update |= artifact_visible;
            }

            return true;
        };
        let stale = !request_matches
            || video.generation != self.thumb_worker.current_generation()
            || !self
                .thumb_worker
                .is_book_artifact_current(&result.book_id, result.book_artifact_generation)
            || !self
                .thumb_worker
                .is_thumbnail_current(&result.book_id, result.thumbnail_generation)
            || result.expected_size != video.expected_size
            || result.expected_modified != video.expected_modified
            || !self
                .model
                .entry_for_selection(&result.book_id)
                .is_some_and(|entry| matches!(entry, LibraryEntry::VideoFile(_)))
            || !self.source_matches_revision(
                &result.book_id,
                snapshot.path.as_ref(),
                video.expected_size,
                video.expected_modified,
            );
        if stale {
            if request_matches && self.clear_video_thumbnail_request(&result.book_id, request) {
                *update |= artifact_visible;
            }
            return true;
        }
        self.clear_video_thumbnail_request(&result.book_id, request);
        let byte_cost = result.pixels.len();
        if let Ok(frame) = gpui_frame(
            DecodedImage {
                width: u32::from(result.width),
                height: u32::from(result.height),
                pixels: Self::take_bgra_pixels_for_upload(result.pixels),
            },
            0,
        ) {
            self.thumbnail_store.mark_ready(&result.book_id);
            self.cache_thumbnail(
                result.book_id.clone(),
                Arc::new(RenderImage::new(vec![frame])),
                byte_cost,
                cx,
            );
            self.set_thumbnail_failure(&result.book_id, false);

            *update |= artifact_visible;
        } else {
            self.set_thumbnail_failure(&result.book_id, true);
            self.remove_cached_thumbnail(&result.book_id, cx);
            *update |= artifact_visible;
        }
        false
    }

    pub(super) fn handle_video_preview_ready(
        &mut self,
        result: VideoPreviewReady,
        update: &mut bool,
        cx: &mut Context<Self>,
    ) {
        let current_session = result.session_id == self.preview.session
            && self.preview.target.as_ref() == Some(&result.book_id);
        let source_matches = self.source_matches_revision(
            &result.book_id,
            result.path.as_ref(),
            result.expected_size,
            result.expected_modified,
        );
        let request_matches = current_session
            && self.preview.video_decode_in_flight
            && self.preview.video_in_flight_percent == Some(result.scene_percent);
        if current_session && !source_matches {
            self.stop_preview(cx);
            *update = true;
        } else if request_matches && source_matches {
            self.preview.accept_video_frame(result.scene_percent);
            let mut conversion_failed = false;
            match gpui_frame(
                DecodedImage {
                    width: u32::from(result.width),
                    height: u32::from(result.height),
                    pixels: Self::take_bgra_pixels_for_upload(result.pixels),
                },
                0,
            ) {
                Ok(frame) => {
                    self.set_preview_image(
                        result.book_id.clone(),
                        Arc::new(RenderImage::new(vec![frame])),
                        cx,
                    );
                    self.preview.complete_video_frame(result.scene_percent);
                    *update = true;
                }
                Err(_) => {
                    self.preview.fail_video_frame_conversion();
                    self.thumb_worker.stop_preview();
                    conversion_failed = true;
                    *update = true;
                }
            }
            if conversion_failed {
                if self.preview.pointer_scrubbing
                    && self
                        .preview
                        .video_requested_percent
                        .is_some_and(|latest| latest != result.scene_percent)
                {
                    // Stop invalidates the worker's current preview session. Rebuild
                    // it with StartVideo before following a newer scrub position.
                    self.restart_video_preview_for_current_target(cx);
                }
            } else if self.preview.pointer_scrubbing {
                if let Some(latest) = self.preview.video_requested_percent
                    && latest != result.scene_percent
                {
                    self.request_video_preview_scene(latest);
                }
            } else {
                self.schedule_video_preview_cycle(cx);
            }
        }
    }

    pub(super) fn handle_video_preview_failure(
        &mut self,
        result: VideoPreviewFailed,
        update: &mut bool,
        cx: &mut Context<Self>,
    ) {
        let current_session = result.session_id == self.preview.session
            && self.preview.target.as_ref() == Some(&result.book_id);
        let source_matches = self.source_matches_revision(
            &result.book_id,
            result.path.as_ref(),
            result.expected_size,
            result.expected_modified,
        );
        let request_matches = current_session
            && self.preview.video_decode_in_flight
            && self.preview.video_in_flight_percent == Some(result.scene_percent);
        if current_session && !source_matches {
            self.stop_preview(cx);
            *update = true;
        } else if request_matches && source_matches {
            let without_image = self.preview.image.is_none();
            let stop_cycle = result.session_ended || without_image;
            self.preview.fail_video_request(stop_cycle);
            if stop_cycle {
                self.thumb_worker.stop_preview();
                *update = true;
            } else {
                if self.preview.pointer_scrubbing
                    && let Some(latest) = self.preview.video_requested_percent
                    && self.preview.video_displayed_percent != Some(latest)
                {
                    self.request_video_preview_scene(latest);
                    *update = true;
                } else if !self.preview.pointer_scrubbing {
                    self.schedule_video_preview_cycle(cx);
                }
            }
        }
    }

    pub(super) fn handle_animated_preview_ready(
        &mut self,
        result: AnimatedPreviewReady,
        update: &mut bool,
        cx: &mut Context<Self>,
    ) {
        let current_session = result.session_id == self.preview.session
            && self.preview.target.as_ref() == Some(&result.book_id);
        let source_matches = self.source_matches_revision(
            &result.book_id,
            result.path.as_ref(),
            result.expected_size,
            result.expected_modified,
        );
        let request_matches = current_session
            && self.preview.animated_started
            && self.preview.scrub_bucket == result.scrub_bucket
            && if result.scrub_bucket.is_some() {
                self.preview.pointer_scrubbing
                    && self.preview.animated_in_flight_bucket == result.scrub_bucket
            } else {
                !self.preview.pointer_scrubbing && !self.preview.animated_unavailable
            };
        if current_session && source_matches {
            self.preview
                .clear_animated_abandon_ack(result.abandon_ack_bucket_mask);
        }
        let newer_frame = self
            .preview
            .animated_last_frame_index
            .is_none_or(|last| result.frame_index > last);
        if current_session && !source_matches {
            self.stop_preview(cx);
            *update = true;
        } else if !request_matches || (result.scrub_bucket.is_none() && !newer_frame) {
            if current_session
                && source_matches
                && (self.preview.animated_in_flight_bucket == result.scrub_bucket
                    || (result.scrub_bucket.is_some()
                        && self.preview.animated_last_submitted_bucket == result.scrub_bucket))
            {
                self.clear_animated_request_if_matches(result.scrub_bucket);
            }
        } else {
            self.clear_animated_request_if_matches(result.scrub_bucket);
            match gpui_frame(
                DecodedImage {
                    width: u32::from(result.width),
                    height: u32::from(result.height),
                    pixels: Self::take_bgra_pixels_for_upload(result.pixels),
                },
                result.delay_ms,
            ) {
                Ok(frame) => {
                    self.set_preview_image(
                        result.book_id.clone(),
                        Arc::new(RenderImage::new(vec![frame])),
                        cx,
                    );
                    self.preview
                        .complete_animated_frame(result.scrub_bucket, result.frame_index);
                    *update = true;
                }
                Err(_) => {
                    self.preview.fail_animated_frame(result.scrub_bucket);
                    if result.scrub_bucket.is_none() {
                        self.thumb_worker.stop_preview();
                        *update = true;
                    }
                }
            }
        }
    }

    pub(super) fn handle_static_preview_ready(
        &mut self,
        result: StaticPreviewReady,
        update: &mut bool,
        cx: &mut Context<Self>,
    ) {
        let current_session = result.session_id == self.preview.session
            && self.preview.target.as_ref() == Some(&result.book_id);
        let source_matches = self.source_matches_revision(
            &result.book_id,
            result.path.as_ref(),
            result.expected_size,
            result.expected_modified,
        );
        if current_session && !source_matches {
            self.stop_preview(cx);
            *update = true;
        } else if current_session
            && source_matches
            && self.preview.static_page == Some(result.page_index)
            && self.preview.static_in_flight_page == Some(result.page_index)
        {
            self.preview.finish_static_page();
            match gpui_frame(
                DecodedImage {
                    width: u32::from(result.width),
                    height: u32::from(result.height),
                    pixels: Self::take_bgra_pixels_for_upload(result.pixels),
                },
                0,
            ) {
                Ok(frame) => {
                    self.set_preview_image(
                        result.book_id.clone(),
                        Arc::new(RenderImage::new(vec![frame])),
                        cx,
                    );
                    self.preview.complete_static_page();
                    *update = true;
                }
                Err(_) => {
                    self.preview.fail_static_page();
                    self.thumb_worker.stop_preview();
                    *update = true;
                }
            }
        }
    }

    pub(super) fn handle_static_preview_failure(
        &mut self,
        result: StaticPreviewFailed,
        update: &mut bool,
        cx: &mut Context<Self>,
    ) {
        let current_session = result.session_id == self.preview.session
            && self.preview.target.as_ref() == Some(&result.book_id);
        let source_matches = self.source_matches_revision(
            &result.book_id,
            result.path.as_ref(),
            result.expected_size,
            result.expected_modified,
        );
        let request_matches = current_session
            && self.preview.static_page == Some(result.page_index)
            && self.preview.static_in_flight_page == Some(result.page_index);
        if current_session && !source_matches {
            self.stop_preview(cx);
            *update = true;
        } else if request_matches && source_matches {
            self.preview.fail_static_page();
            self.thumb_worker.stop_preview();
        }
    }

    pub(super) fn handle_animated_preview_failure(
        &mut self,
        result: AnimatedPreviewFailed,
        update: &mut bool,
        cx: &mut Context<Self>,
    ) {
        let current_session = result.session_id == self.preview.session
            && self.preview.target.as_ref() == Some(&result.book_id);
        let source_matches = self.source_matches_revision(
            &result.book_id,
            result.path.as_ref(),
            result.expected_size,
            result.expected_modified,
        );
        let request_matches = current_session
            && self.preview.animated_started
            && self.preview.scrub_bucket == result.scrub_bucket
            && if result.scrub_bucket.is_some() {
                self.preview.pointer_scrubbing
                    && self.preview.animated_in_flight_bucket == result.scrub_bucket
            } else {
                !self.preview.pointer_scrubbing && !self.preview.animated_unavailable
            };
        if current_session && source_matches {
            self.preview
                .clear_animated_abandon_ack(result.abandon_ack_bucket_mask);
        }
        if current_session && !source_matches {
            self.stop_preview(cx);
            *update = true;
        } else if request_matches && source_matches {
            self.clear_animated_request_if_matches(result.scrub_bucket);
            if !result.abandon_ack {
                self.preview.fail_animated_request(result.scrub_bucket);
                if result.scrub_bucket.is_none() {
                    self.thumb_worker.stop_preview();
                    *update |= self.preview.image.is_none();
                }
            }
        } else if current_session
            && source_matches
            && (self.preview.animated_in_flight_bucket == result.scrub_bucket
                || (result.scrub_bucket.is_some()
                    && self.preview.animated_last_submitted_bucket == result.scrub_bucket))
        {
            self.clear_animated_request_if_matches(result.scrub_bucket);
        }
    }

    pub(super) fn handle_animated_preview_unavailable(
        &mut self,
        result: AnimatedPreviewUnavailable,
        update: &mut bool,
        cx: &mut Context<Self>,
    ) {
        let current_session = result.session_id == self.preview.session
            && self.preview.target.as_ref() == Some(&result.book_id);
        let source_matches = self.source_matches_revision(
            &result.book_id,
            result.path.as_ref(),
            result.expected_size,
            result.expected_modified,
        );
        let request_matches = current_session
            && self.preview.animated_started
            && self.preview.scrub_bucket == result.scrub_bucket
            && if result.scrub_bucket.is_some() {
                self.preview.pointer_scrubbing
                    && self.preview.animated_in_flight_bucket == result.scrub_bucket
            } else {
                !self.preview.pointer_scrubbing
            };
        if current_session && source_matches {
            self.preview.animated_abandon_bucket_mask &= !result.abandon_ack_bucket_mask;
        }
        if current_session && !source_matches {
            self.stop_preview(cx);
            *update = true;
        } else if request_matches && source_matches {
            self.clear_animated_request_if_matches(result.scrub_bucket);
            self.preview.mark_animated_unavailable();
            self.thumb_worker.stop_preview();
            *update = true;
        }
    }
}
