use super::*;
#[derive(Clone, Copy)]
pub(super) enum PreviewPointerKind {
    Video,
    Image,
    Archive,
    FolderBook,
    Other,
}

impl LibraryWindow {
    pub(super) fn sync_preview_window_lifecycle(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if !window.is_window_active() || !window.is_window_hovered() || !window.is_visible() {
            self.suspend_preview_for_window(cx);
        } else if self.preview.window_suspended {
            self.preview.window_suspended = false;
            let pointer = window.mouse_position();
            self.refresh_hover_preview_at_pointer(pointer.x / px(1.), pointer.y / px(1.), cx);
        }
    }

    pub(super) fn suspend_preview_for_window(&mut self, cx: &mut Context<Self>) {
        if !self.preview.window_suspended {
            self.preview.window_suspended = true;
            self.stop_preview(cx);
        }
    }

    pub(super) fn preview_image_identity(&self) -> Option<usize> {
        self.preview
            .image
            .as_ref()
            .map(|(_, image)| Arc::as_ptr(image) as usize)
    }

    pub(super) fn start_preview_by_id(&mut self, id: &BookId, cx: &mut Context<Self>) {
        if self.preview.window_suspended {
            return;
        }
        let Some(entry) = self.model.entry_for_selection(id).cloned() else {
            return;
        };
        self.start_preview(entry, cx);
    }

    pub(super) fn source_revision_for_entry(
        &self,
        entry: &LibraryEntry,
    ) -> Option<(Arc<Path>, u64, Option<SystemTime>)> {
        let id = preview_id(entry)?;
        let revision = self.source_revision_for_id(&id)?;
        (revision.0.as_ref() == entry.path()).then_some(revision)
    }

    pub(super) fn source_revision_for_id(
        &self,
        id: &BookId,
    ) -> Option<(Arc<Path>, u64, Option<SystemTime>)> {
        let snapshot = self.model.source_snapshots.get(id)?;
        Some((Arc::clone(&snapshot.path), snapshot.size, snapshot.modified))
    }

    pub(super) fn source_matches_revision(
        &self,
        id: &BookId,
        path: &Path,
        expected_size: u64,
        expected_modified: Option<SystemTime>,
    ) -> bool {
        let Some(snapshot) = self.model.source_snapshots.get(id) else {
            return false;
        };
        let entry = self.model.entry_for_selection(id);
        let entry_is_previewable = entry
            .as_ref()
            .is_some_and(|entry| preview_id(entry).as_ref() == Some(id));
        let Some(entry) = entry.filter(|_| entry_is_previewable) else {
            return false;
        };
        let is_folder_book = matches!(entry, LibraryEntry::FolderBook(_));
        if snapshot.path.as_ref() != path
            || (!is_folder_book && snapshot.size != expected_size)
            || snapshot.modified != expected_modified
        {
            return false;
        }
        let Ok(current) = std::fs::metadata(snapshot.path.as_ref()) else {
            return false;
        };
        let current_modified = current.modified().ok();
        if is_folder_book {
            current_modified == expected_modified
        } else {
            current.len() == expected_size && current_modified == expected_modified
        }
    }

    pub(super) fn request_static_preview_page(
        &mut self,
        book_id: &BookId,
        page_index: u32,
        page_count: usize,
    ) {
        // A failed page should not disable scrubbing to every other page. The
        // failure suppresses another request for the same page through the
        // preview_static_page equality check above, and a new page gets its own
        // independent attempt.
        if !self
            .preview
            .prepare_static_page_request(page_index, page_count)
        {
            return;
        }
        let Some((path, expected_size, expected_modified)) = self.source_revision_for_id(book_id)
        else {
            return;
        };
        self.preview.start_static_request(page_index);
        self.thumb_worker
            .request_static_preview_page(StaticPreviewTask {
                session_id: self.preview.session,
                book_id: book_id.clone(),
                path,
                target_width: self.app_settings.clamped_display_w(),
                expected_size,
                expected_modified,
                page_index,
                page_count,
            });
    }

    pub(super) fn request_animated_preview_scrub(&mut self, book_id: &BookId, bucket: u16) {
        if !self.preview.prepare_animated_scrub(bucket) {
            return;
        }
        let Some((path, expected_size, expected_modified)) = self.source_revision_for_id(book_id)
        else {
            return;
        };
        let Some(transition) = self.preview.begin_animated_scrub(bucket) else {
            return;
        };
        match transition {
            AnimatedPreviewScrubTransition::Cancel {
                request_bucket,
                abandon_mask,
                decode_in_flight,
            } => {
                let cancelled = self
                    .thumb_worker
                    .cancel_animated_preview_scrub(self.preview.session, request_bucket);
                if cancelled {
                    self.preview.animated_scrub_cancelled(decode_in_flight);
                }
                if abandon_mask != 0 {
                    self.thumb_worker
                        .abandon_animated_preview_scrub(self.preview.session, abandon_mask);
                }
            }
            AnimatedPreviewScrubTransition::Request {
                bucket,
                abandon_mask,
                start_worker,
            } => {
                let task = AnimatedPreviewTask {
                    session_id: self.preview.session,
                    book_id: book_id.clone(),
                    path,
                    target_width: self.app_settings.clamped_display_w(),
                    expected_size,
                    expected_modified,
                    scrub_bucket: Some(bucket),
                    scrub_bucket_count: GPUI_PREVIEW_SCRUB_BUCKET_COUNT,
                    abandon_bucket_mask: abandon_mask,
                };
                if start_worker {
                    self.thumb_worker.start_animated_preview(task);
                } else {
                    self.thumb_worker
                        .request_animated_preview_scrub_with_abandon(task, abandon_mask);
                }
            }
        }
    }

    pub(super) fn clear_animated_request_if_matches(&mut self, scrub_bucket: Option<u16>) {
        self.preview.clear_animated_request_if_matches(scrub_bucket);
    }

    pub(super) fn preview_cell_at_pointer(&self, x: f32, y: f32) -> Option<usize> {
        let viewport = self.grid_scroll.bounds();
        if !viewport.contains(&point(px(x), px(y))) {
            return None;
        }
        let geometry = self.grid_geometry?;
        let offset = self.grid_scroll.offset();
        geometry.index_at_content_point(
            x - viewport.origin.x / px(1.) - offset.x / px(1.),
            y - viewport.origin.y / px(1.) - offset.y / px(1.),
            self.model.visible_count(),
        )
    }

    pub(super) fn refresh_hover_preview_at_pointer(
        &mut self,
        x: f32,
        y: f32,
        cx: &mut Context<Self>,
    ) {
        if self.app_settings.library_view_mode == LibraryViewMode::Details {
            self.stop_preview(cx);
            return;
        }
        if self.preview.window_suspended {
            return;
        }
        let Some(at) = self.preview_cell_at_pointer(x, y) else {
            self.stop_preview(cx);
            return;
        };
        let Some(id) = self.model.visible_entry(at).and_then(preview_id) else {
            self.stop_preview(cx);
            return;
        };
        let geometry = self.grid_geometry.expect("preview cell has grid geometry");
        let viewport = self.grid_scroll.bounds();
        let offset = self.grid_scroll.offset();
        let (card_left, _) = geometry.cell_screen_origin(
            at,
            viewport.origin.x / px(1.),
            viewport.origin.y / px(1.),
            offset.x / px(1.),
            offset.y / px(1.),
        );
        let pointer_context = PreviewPointerContext {
            book_id: id.clone(),
            in_title_hud: false,
            normalized_x: ((x - card_left) / geometry.thumb_width.max(1.0)).clamp(0.0, 1.0),
            screen_x: x,
            screen_y: y,
        };
        self.rearm_hovered_preview(id, Some(pointer_context), cx);
    }

    pub(super) fn refresh_hover_preview_after_scan(
        &mut self,
        x: f32,
        y: f32,
        cx: &mut Context<Self>,
    ) {
        if self.app_settings.library_view_mode == LibraryViewMode::Details {
            self.stop_preview(cx);
            return;
        }
        let Some(at) = self.preview_cell_at_pointer(x, y) else {
            self.stop_preview(cx);
            return;
        };
        let Some(_id) = self.model.visible_entry(at).and_then(preview_id) else {
            self.stop_preview(cx);
            return;
        };
        self.refresh_hover_preview_at_pointer(x, y, cx);
    }

    pub(super) fn preview_pointer_move(
        &mut self,
        at: usize,
        x: f32,
        y: f32,
        cx: &mut Context<Self>,
    ) {
        if self.app_settings.library_view_mode == LibraryViewMode::Details {
            self.stop_preview(cx);
            return;
        }
        if self.preview.window_suspended {
            return;
        }
        let Some(entry) = self.model.visible_entry(at) else {
            return;
        };
        let Some(id) = preview_id(entry) else {
            return;
        };
        let kind = match entry {
            LibraryEntry::VideoFile(_) => PreviewPointerKind::Video,
            LibraryEntry::ImageFile(_) => PreviewPointerKind::Image,
            LibraryEntry::Archive(_) => PreviewPointerKind::Archive,
            LibraryEntry::FolderBook(_) => PreviewPointerKind::FolderBook,
            LibraryEntry::Folder(_) => PreviewPointerKind::Other,
        };
        let static_page_count = match kind {
            PreviewPointerKind::Archive | PreviewPointerKind::FolderBook => {
                self.model.static_page_count_for_id(&id)
            }
            _ => None,
        };
        let Some(geometry) = self.grid_geometry else {
            return;
        };
        let thumb_w = geometry.thumb_width;
        let thumb_h = geometry.thumb_height;
        let viewport = self.grid_scroll.bounds();
        let offset = self.grid_scroll.offset();
        let (card_left, card_top) = geometry.cell_screen_origin(
            at,
            viewport.origin.x / px(1.),
            viewport.origin.y / px(1.),
            offset.x / px(1.),
            offset.y / px(1.),
        );
        let line_height = (self.app_settings.library_hud_font_size() + 2.0).max(14.0);
        let title_height = line_height * 3.0 + 6.0;
        let title_top = card_top + thumb_h - title_height;
        let normalized_x = ((x - card_left) / thumb_w.max(1.0)).clamp(0.0, 1.0);
        let in_title_hud = self.app_settings.library_hud_mode == LibraryHudMode::On
            && x >= card_left
            && x <= card_left + thumb_w
            && y >= title_top
            && y <= card_top + thumb_h;
        let target_was_same = self.preview.target.as_ref() == Some(&id);
        let preview_image_identity_before = self.preview_image_identity();
        self.preview.set_pointer_context(PreviewPointerContext {
            book_id: id.clone(),
            in_title_hud,
            normalized_x,
            screen_x: x,
            screen_y: y,
        });

        enum ScrubTarget {
            Video(u8),
            Animated(u16),
            Static(u32),
        }
        let scrub_target = if in_title_hud {
            match kind {
                PreviewPointerKind::Video => {
                    let scene = ((normalized_x * f32::from(VIDEO_PREVIEW_SCENE_COUNT)).floor()
                        as u8)
                        .min(VIDEO_PREVIEW_SCENE_COUNT - 1);
                    Some(ScrubTarget::Video(
                        VIDEO_PREVIEW_FIRST_SCENE_PERCENT
                            .saturating_add(scene.saturating_mul(VIDEO_PREVIEW_STEP_PERCENT)),
                    ))
                }
                PreviewPointerKind::Image => {
                    let bucket = ((normalized_x * f32::from(GPUI_PREVIEW_SCRUB_BUCKET_COUNT))
                        .floor() as u16)
                        .min(GPUI_PREVIEW_SCRUB_BUCKET_COUNT - 1);
                    Some(ScrubTarget::Animated(bucket))
                }
                PreviewPointerKind::Archive | PreviewPointerKind::FolderBook => {
                    match static_page_count {
                        Some(page_count @ 2..) => Some(ScrubTarget::Static(
                            (normalized_x * (page_count - 1) as f32).round() as u32,
                        )),
                        Some(1) => {
                            let bucket = ((normalized_x
                                * f32::from(GPUI_PREVIEW_SCRUB_BUCKET_COUNT))
                            .floor() as u16)
                                .min(GPUI_PREVIEW_SCRUB_BUCKET_COUNT - 1);
                            Some(ScrubTarget::Animated(bucket))
                        }
                        _ => None,
                    }
                }
                PreviewPointerKind::Other => None,
            }
        } else {
            None
        };

        let Some(scrub_target) = scrub_target else {
            self.leave_preview_pointer_scrub(&id, kind, cx);
            return;
        };
        if matches!(kind, PreviewPointerKind::Video) && self.preview.target.as_ref() != Some(&id) {
            return;
        }
        let wants_static = matches!(&scrub_target, ScrubTarget::Static(_));
        let preview_is_static = self.preview.static_page.is_some();
        if (self.preview.target.as_ref() != Some(&id) || wants_static != preview_is_static)
            && let Some(entry) = self.model.entry_for_selection(&id).cloned()
        {
            self.start_preview(entry, cx);
        }
        self.preview.begin_pointer_scrub();
        match scrub_target {
            ScrubTarget::Video(scene_percent) => {
                if self.preview.video_scrub_requested(scene_percent) {
                    self.request_video_preview_scene(scene_percent);
                }
            }
            ScrubTarget::Animated(bucket) => {
                self.request_animated_preview_scrub(&id, bucket);
            }
            ScrubTarget::Static(page_index) => {
                let Some(page_count @ 2..) = static_page_count else {
                    return;
                };
                self.request_static_preview_page(&id, page_index, page_count);
            }
        }
        let preview_target_changed = !target_was_same && self.preview.target.as_ref() == Some(&id);
        let preview_image_changed = preview_image_identity_before != self.preview_image_identity();
        if preview_target_changed || preview_image_changed {
            cx.notify();
        }
    }

    pub(super) fn leave_preview_pointer_scrub(
        &mut self,
        id: &BookId,
        kind: PreviewPointerKind,
        cx: &mut Context<Self>,
    ) {
        if !self.preview.pointer_scrubbing || Some(id) != self.preview.target.as_ref() {
            return;
        }
        let preview_target_before = self.preview.target.clone();
        let preview_image_identity_before = self.preview_image_identity();
        let static_page_scrub_ended = self.preview.static_page.is_some();
        match kind {
            PreviewPointerKind::Video => {
                self.preview.leave_video_scrub();
                self.schedule_video_preview_cycle(cx);
            }
            PreviewPointerKind::Image
            | PreviewPointerKind::Archive
            | PreviewPointerKind::FolderBook => {
                if static_page_scrub_ended {
                    // Original transitions a static page scrub to Animated Auto
                    // as a new hover target, so its 300 ms deadline starts over.
                    self.rearm_hovered_preview(
                        id.clone(),
                        self.preview.pointer_context.clone(),
                        cx,
                    );
                    return;
                }
                self.preview.leave_animated_scrub();
                if !self.preview.animated_unavailable
                    && !self.preview.animated_failed
                    && let Some((path, expected_size, expected_modified)) =
                        self.source_revision_for_id(id)
                {
                    self.preview.begin_animated_auto_resume();
                    self.thumb_worker
                        .resume_animated_preview_auto(AnimatedPreviewTask {
                            session_id: self.preview.session,
                            book_id: id.clone(),
                            path,
                            target_width: self.app_settings.clamped_display_w(),
                            expected_size,
                            expected_modified,
                            scrub_bucket: None,
                            scrub_bucket_count: GPUI_PREVIEW_SCRUB_BUCKET_COUNT,
                            abandon_bucket_mask: 0,
                        });
                }
            }
            PreviewPointerKind::Other => {}
        }
        let preview_target_changed = self.preview.target != preview_target_before;
        let preview_image_changed = preview_image_identity_before != self.preview_image_identity();
        if preview_target_changed || preview_image_changed {
            cx.notify();
        }
    }

    pub(super) fn rearm_hovered_preview(
        &mut self,
        id: BookId,
        pointer_context: Option<PreviewPointerContext>,
        cx: &mut Context<Self>,
    ) {
        if self.preview.window_suspended {
            return;
        }
        if self.preview.video_failed && self.preview.target.as_ref() == Some(&id) {
            // A stale list/pointer refresh must not reopen a failed video session.
            // Leaving the card clears the target; a later real hover can start anew.
            return;
        }
        let Some(entry) = self
            .model
            .entries
            .iter()
            .find(|entry| preview_id(entry).as_ref() == Some(&id))
            .cloned()
        else {
            self.stop_preview(cx);
            return;
        };

        let pointer_in_title = pointer_context
            .as_ref()
            .filter(|context| context.book_id == id)
            .is_some_and(|context| context.in_title_hud);
        let needs_delay = match &entry {
            LibraryEntry::VideoFile(_) => true,
            LibraryEntry::ImageFile(_) => !pointer_in_title,
            LibraryEntry::Archive(_) | LibraryEntry::FolderBook(_) => {
                !pointer_in_title || self.model.static_page_count(&entry).is_none()
            }
            LibraryEntry::Folder(_) => false,
        };
        self.stop_preview(cx);
        self.preview.enter_hover(
            id.clone(),
            (-(self.grid_scroll.offset().y / px(1.))).max(0.0),
            pointer_context.filter(|context| context.book_id == id),
        );
        let generation = self.preview.hover_generation;
        if needs_delay {
            cx.spawn(async move |weak, cx| {
                cx.background_executor().timer(PREVIEW_HOVER_DELAY).await;
                let _ = weak.update(cx, |this, cx| {
                    let current = this.preview.hover_generation == generation
                        && this.preview.hovered.as_ref() == Some(&id)
                        && this.preview.target.as_ref() != Some(&id);

                    if current {
                        this.start_preview(entry, cx);
                    }
                });
            })
            .detach();
        } else {
            self.start_preview(entry, cx);
        }
    }

    pub(super) fn stop_preview(&mut self, cx: &mut Context<Self>) -> bool {
        let preview_target_changed = self.preview.target.is_some();
        let preview_image_identity_before = self.preview_image_identity();
        self.thumb_worker.stop_preview();
        self.clear_preview_image(cx);
        self.preview.stop();
        let preview_image_changed = preview_image_identity_before != self.preview_image_identity();
        let should_notify = preview_target_changed || preview_image_changed;
        if should_notify {
            cx.notify();
        }
        should_notify
    }
}
