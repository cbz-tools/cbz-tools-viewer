use super::*;

impl ViewerDocument {
    pub(super) fn accept_result(
        &mut self,
        mut result: ViewerResult,
        outcome: &mut ViewerPollOutcome,
    ) -> bool {
        let is_animation_request = !matches!(result.request_kind, ViewerRequestKind::Display);
        let Some(page) = self.requests.remove(&result.request_id) else {
            return false;
        };
        if is_animation_request {
            outcome.animation_recheck = true;
        }

        let animation_request_kind = if is_animation_request {
            let Some(request_slot) = self
                .animation_stream_request_ids
                .iter()
                .position(|request_id| *request_id == Some(result.request_id))
            else {
                return false;
            };
            self.animation_stream_request_ids[request_slot] = None;
            self.animation_stream_request_kinds[request_slot].take()
        } else {
            None
        };
        if result.cancelled {
            tracing::trace!(
                "[interactive-request-cancelled] request_id={} kind={:?} page={} nav_id={} worker={}",
                result.request_id,
                result.kind,
                page,
                result.nav_id,
                result.worker
            );
            if is_animation_request {
                if let Some(stream) = self.animations.get_mut(&page) {
                    stream.defer_retry(Instant::now());
                }
            } else if result.kind == ViewerResultKind::Display {
                let cancelled_group =
                    self.pending_interactive_group
                        .as_ref()
                        .is_some_and(|group| {
                            group.left_request_id == Some(result.request_id)
                                || group.right_request_id == Some(result.request_id)
                        });
                if cancelled_group {
                    if let Some(group) = self.pending_interactive_group.take() {
                        for request_id in [group.left_request_id, group.right_request_id]
                            .into_iter()
                            .flatten()
                        {
                            self.requests.remove(&request_id);
                        }
                    }
                    self.interactive_inflight_even_page = None;
                    self.interactive_inflight_odd_page = None;
                    outcome.requeue_visible = true;
                }
            }
            outcome.changed = true;
            return true;
        }

        if result.kind == ViewerResultKind::Display
            && !is_animation_request
            && self.pending_interactive_group.is_some()
        {
            let Some(merged) = self.absorb_interactive_partial(result) else {
                return true;
            };
            result = merged;
        }
        if is_animation_request {
            return self.accept_animation_result(page, result, animation_request_kind);
        }
        if result.kind == ViewerResultKind::Display {
            self.adopt_page_count_if_empty(result.page_count);
        }
        let result_on_current_navigation_path = self.result_is_on_current_navigation_path(&result);
        if let Some(error) = result.error {
            outcome.requeue_visible |= self.current != self.requested_current;
            outcome.display_error = true;
            let animation_request_ids = self.requests.keys().copied().collect::<Vec<_>>();
            for request_id in animation_request_ids {
                self.requests.remove(&request_id);
            }
            self.clear_animation_stream_state();
            if self.current != result.view_idx {
                self.errors.clear();
            } else {
                for result_page in [result.page_left, result.page_right].into_iter().flatten() {
                    self.errors.insert(result_page, error.clone());
                    self.bump_page_revision(result_page);
                }
            }

            return true;
        }
        if result.kind == ViewerResultKind::Display
            && self.navigation_mode == NavigationMode::FollowLatest
            && self.requested_current != self.current
            && self.current != result.view_idx
            && !result_on_current_navigation_path
        {
            outcome.requeue_visible = true;

            return true;
        }
        if result.kind == ViewerResultKind::Display
            && self.navigation_mode == NavigationMode::FollowLatest
            && self.requested_current != self.current
            && result_on_current_navigation_path
        {
            self.requested_current = result.view_idx;
        }
        match result.kind {
            ViewerResultKind::Display => self.accept_display_pages(&mut result),
            ViewerResultKind::AnimationFramesChunk => unreachable!("chunks handled above"),
        }
        if result.kind == ViewerResultKind::Display && self.current != result.view_idx {
            self.displayed_current = Some(result.view_idx);
        }
        if result.kind == ViewerResultKind::Display {
            self.visible_commit_pending = true;
            self.active_animation_stream_view = (result.left_is_animation_stream
                || result.right_is_animation_stream)
                .then_some(result.view_idx);
        }

        self.prune();
        true
    }

    fn accept_animation_result(
        &mut self,
        page: u32,
        mut result: ViewerResult,
        animation_request_kind: Option<ViewerRequestKind>,
    ) -> bool {
        let Some(request_kind) = animation_request_kind else {
            if let Some(stream) = self.animations.get_mut(&page) {
                stream.defer_retry(Instant::now());
            }
            return false;
        };
        let visible_view = self.visible_current();
        let start_mode = match request_kind {
            ViewerRequestKind::AnimationStreamStart(mode) => Some(mode),
            ViewerRequestKind::AnimationStreamFill => None,
            ViewerRequestKind::Display => unreachable!("display request in animation slot"),
        };
        let restart_request = start_mode.is_some();
        let restart_can_activate = start_mode == Some(AnimationStartMode::Replace)
            && self.active_animation_stream_view.is_none();
        let stale = if self.displayed_current != Some(self.current) {
            Some("display not committed")
        } else if self.navigation_mode == NavigationMode::FollowLatest {
            Some("FollowLatest")
        } else if result.nav_id != self.active_nav_id {
            Some("nav_id changed")
        } else if result.request_kind != request_kind {
            Some("request kind changed")
        } else if result.view_idx != visible_view {
            Some("visible view changed")
        } else if self.active_animation_stream_view != Some(visible_view) && !restart_can_activate {
            Some("active stream view changed")
        } else if !self.visible_pages().contains(&page) {
            Some("page no longer visible")
        } else if RenderSignature::from_decode_request(
            result.request_quality,
            result.request_display_w,
            result.request_display_h,
            result.request_max_tex_side,
            result.request_full_equivalent_w,
        ) != self.current_display_signature(page)
        {
            Some("render conditions changed")
        } else {
            None
        };
        let rejected = stale.or(if result.error.is_some() {
            Some("decoder error")
        } else if result.kind != ViewerResultKind::AnimationFramesChunk {
            Some("no animation chunk returned")
        } else {
            None
        });
        let request_signature = RenderSignature::from_decode_request(
            result.request_quality,
            result.request_display_w,
            result.request_display_h,
            result.request_max_tex_side,
            result.request_full_equivalent_w,
        );
        if rejected.is_some() {
            if let Some(stream) = self.animations.get_mut(&page) {
                let failure = stale
                    .is_none()
                    .then_some(result.animation_stream_failure)
                    .flatten();
                stream.handle_failure(Instant::now(), restart_request, request_signature, failure);
            }
            return false;
        }
        let Some(frames) = result.left.take() else {
            if let Some(stream) = self.animations.get_mut(&page) {
                stream.handle_failure(
                    Instant::now(),
                    restart_request,
                    request_signature,
                    Some(AnimationStreamFailure::InvalidInput),
                );
            }
            return false;
        };
        if !result.left_is_animation_stream {
            self.animations.remove(&page);
            self.ready_animations.remove(&page);
            self.animated_pages.remove(&page);
            let content_identity = result.left_content_identity.unwrap_or_else(|| {
                crate::infra::cache::viewer_bgra::BgraContentIdentity {
                    fingerprint: None,
                    revision: crate::infra::cache::viewer_bgra::next_content_revision(),
                }
            });
            self.insert_frame_signature(page, request_signature, frames, content_identity);
            if !self
                .visible_pages()
                .iter()
                .any(|visible_page| self.animations.contains_key(visible_page))
            {
                self.active_animation_stream_view = None;
            }
            return true;
        }
        self.animated_pages.insert(page);
        if frames.is_empty() && (restart_request || !result.left_stream_exhausted) {
            if let Some(stream) = self.animations.get_mut(&page) {
                stream.handle_failure(Instant::now(), restart_request, request_signature, None);
            }
            return false;
        }
        let result_gpu_safety_side = crate::infra::worker::viewer_loader::animation_gpu_safety_side(
            result.left_orig_w,
            result.left_orig_h,
            result.request_max_tex_side,
        );
        if crate::infra::worker::viewer_loader::animation_gpu_safety_side(
            result.left_orig_w,
            result.left_orig_h,
            self.max_texture_side,
        ) != result_gpu_safety_side
        {
            if let Some(stream) = self.animations.get_mut(&page) {
                stream.handle_failure(Instant::now(), restart_request, request_signature, None);
            }
            return false;
        }
        let target_changed = self.animations.get(&page).is_none_or(|stream| {
            stream.target_changed(
                result.left_orig_w,
                result.left_orig_h,
                result.request_max_tex_side,
            )
        });
        let replace_stream = start_mode == Some(AnimationStartMode::Replace) || target_changed;
        if replace_stream {
            let revision = self
                .animations
                .get(&page)
                .map_or(1, |stream| stream.revision.wrapping_add(1));
            let mut stream = AnimationStream::new(frames.as_ref(), result.left_stream_exhausted)
                .with_render_target(
                    result.left_orig_w,
                    result.left_orig_h,
                    result.request_max_tex_side,
                );
            stream.revision = revision;
            stream.decode_failure = self
                .animations
                .get(&page)
                .and_then(|old| old.decode_failure)
                .filter(|(target, failure)| {
                    *target == request_signature
                        && *failure == AnimationDecodeFailure::RestartAttempted
                });
            self.bump_page_revision(page);
            self.animations.insert(page, stream);
        } else if let Some(stream) = self.animations.get_mut(&page) {
            stream.append(
                frames.as_ref(),
                result.left_stream_exhausted,
                start_mode == Some(AnimationStartMode::LoopAppend),
            );
        }
        if start_mode == Some(AnimationStartMode::Replace) {
            self.active_animation_stream_view = Some(result.view_idx);
        }
        true
    }

    fn accept_display_pages(&mut self, result: &mut ViewerResult) {
        let render_target_max_tex_side = result.request_max_tex_side;
        let left_is_animated = result.left_is_animation_stream || result.left_is_animation_ready;
        let right_is_animated = result.right_is_animation_stream || result.right_is_animation_ready;
        let animation_start_baseline = (left_is_animated && right_is_animated).then(Instant::now);
        let signature = RenderSignature::from_decode_request(
            result.request_quality,
            result.request_display_w,
            result.request_display_h,
            result.request_max_tex_side,
            result.request_full_equivalent_w,
        );
        for (
            result_page,
            frames,
            content_identity,
            is_animation_stream,
            is_animation_ready,
            exhausted,
            canvas_w,
            canvas_h,
        ) in [
            (
                result.page_left,
                result.left.take(),
                result.left_content_identity,
                result.left_is_animation_stream,
                result.left_is_animation_ready,
                result.left_stream_exhausted,
                result.left_orig_w,
                result.left_orig_h,
            ),
            (
                result.page_right,
                result.right.take(),
                result.right_content_identity,
                result.right_is_animation_stream,
                result.right_is_animation_ready,
                result.right_stream_exhausted,
                result.right_orig_w,
                result.right_orig_h,
            ),
        ] {
            let Some(result_page) = result_page else {
                continue;
            };
            let Some(frames) = frames else {
                continue;
            };
            self.display_result_pages.insert(result_page);
            if is_animation_stream {
                self.ready_animations.remove(&result_page);
                self.animated_pages.insert(result_page);
            } else if is_animation_ready && frames.len() > 1 {
                self.animations.remove(&result_page);
                self.animated_pages.remove(&result_page);
            } else {
                self.animations.remove(&result_page);
                self.ready_animations.remove(&result_page);
                self.animated_pages.remove(&result_page);
            }
            if is_animation_stream {
                self.bump_page_revision(result_page);
                let revision = self
                    .animations
                    .get(&result_page)
                    .map_or(1, |stream| stream.revision.wrapping_add(1));
                let mut stream = AnimationStream::new(frames.as_ref(), exhausted)
                    .with_render_target(canvas_w, canvas_h, render_target_max_tex_side);
                if let Some(baseline) = animation_start_baseline {
                    stream.synchronize_initial_start(baseline);
                }
                stream.revision = revision;
                self.animations.insert(result_page, stream);
            } else if is_animation_ready && frames.len() > 1 {
                self.bump_page_revision(result_page);
                let revision = self
                    .ready_animations
                    .get(&result_page)
                    .map_or(1, |animation| animation.revision.wrapping_add(1));
                let baseline = animation_start_baseline.unwrap_or_else(Instant::now);
                self.ready_animations.insert(
                    result_page,
                    AnimationReady::new(frames, signature, revision, baseline),
                );
            } else if !frames.is_empty() {
                let content_identity = content_identity.unwrap_or_else(|| {
                    crate::infra::cache::viewer_bgra::BgraContentIdentity {
                        fingerprint: None,
                        revision: crate::infra::cache::viewer_bgra::next_content_revision(),
                    }
                });
                self.insert_frame_signature(result_page, signature, frames, content_identity);
            }
        }
    }

    /// Record reading progress only after a frame from the current visible set
    /// has been selected for display. Background neighbor decodes must not mark
    /// a book as read or move its resume point.
    pub fn record_visible_display(
        &mut self,
        gpu_cache_hits: &[u32],
        target_display_ready: bool,
    ) -> bool {
        if !self.visible_commit_pending {
            return false;
        }
        if self.visible_current() == self.current && !target_display_ready {
            return false;
        }
        self.visible_commit_pending = false;
        let visible_page = self.visible_current();
        self.displayed_current = Some(visible_page);
        self.requested_current = visible_page;
        if visible_page == self.current {
            self.navigation_mode = NavigationMode::Sequential;
        }
        let (left_page, right_page) = display_pages_for_physical_page(
            visible_page,
            self.page_count,
            &self.spread_setting,
            self.cover_blank,
            self.auto_plan.as_deref(),
        );
        self.reading_session
            .record_display_commit(left_page, right_page, self.page_count as usize);
        self.spad_display_stable = true;
        let animation_stream_request_in_flight = self
            .animation_stream_request_ids
            .iter()
            .any(Option::is_some);
        if self.prefetch_dir == 0
            && self.active_animation_stream_view.is_none()
            && !animation_stream_request_in_flight
        {
            self.prefetch_dir = 1;
        }
        let requeued_current =
            visible_page != self.current && self.pending_interactive_group.is_none();
        if requeued_current {
            self.requested_current = self.current;
            self.prefetch_anchor_view = self.current;
        } else if self.active_animation_stream_view.is_none() && !animation_stream_request_in_flight
        {
            self.prefetch_anchor_view = self.interactive_request_anchor_page().navigation_page();
        }
        if self.spad_schedules.is_empty() {
            self.refresh_background_streaming();
        } else {
            self.refresh_spad_budget_plan();
        }
        self.dispatch_spad_requests();
        if requeued_current {
            self.enqueue_visible_and_neighbors_with_gpu_cache_hits(gpu_cache_hits);
        }
        requeued_current
    }

    pub fn has_pending_interactive_display(&self) -> bool {
        self.pending_interactive_group.is_some()
    }

    pub fn visible_commit_pending(&self) -> bool {
        self.visible_commit_pending
    }

    pub fn take_reading_session_snapshot(&mut self) -> Option<ReadingSessionSnapshot> {
        self.reading_session.begin_notification()
    }

    pub fn complete_reading_session_notification(&mut self) {
        self.reading_session.complete_notification();
    }

    pub fn discard_reading_session_notification(&mut self) {
        self.reading_session.discard_notification();
    }

    pub fn animation_frame(&self, page: u32) -> Option<&FrameData> {
        if let Some(animation) = self.ready_animations.get(&page) {
            return animation.frame(self.current_display_signature(page));
        }
        self.animations.get(&page)?.queued.front()
    }

    pub fn has_visible_animation(&self, pages: &[u32]) -> bool {
        pages.iter().any(|page| {
            self.animations.contains_key(page) || self.ready_animations.contains_key(page)
        })
    }

    pub fn is_animated_page(&self, page: u32) -> bool {
        self.animated_pages.contains(&page) || self.ready_animations.contains_key(&page)
    }

    pub fn animation_revision(&self, page: u32) -> Option<u64> {
        self.animations
            .get(&page)
            .map(|animation| animation.revision)
            .or_else(|| {
                let animation = self.ready_animations.get(&page)?;
                animation
                    .frame(self.current_display_signature(page))
                    .map(|_| animation.revision)
            })
    }
}
