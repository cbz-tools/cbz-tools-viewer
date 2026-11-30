use super::*;

impl ViewerWindow {
    /// Resolves and snapshots page state in the coordinator. The Canvas Entity
    /// only turns this immutable input into GPUI elements and reports paint
    /// outcomes back through deferred callbacks.
    pub(super) fn pages(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        prepared: PreparedViewerPages,
    ) -> AnyElement {
        let language = self.app_settings.ui_language;
        let retained_book_display = prepared.retained_book_display;
        if self.document.is_none() && !retained_book_display {
            self.l1_frames.pending_frame_drops.extend(
                self.l1_frames
                    .visible_oversize_frames
                    .drain()
                    .map(|(_, (_, image))| image),
            );
            self.l1_frames.pending_frame_drops.extend(
                self.l1_frames
                    .unkeyed_visible_frames
                    .drain()
                    .filter_map(|(_, fallback)| fallback.image),
            );
            self.clear_canvas_snapshot(window, cx);
            if let Some(error) = self.open_error.as_ref() {
                return Self::page_error_view(error, language, cx);
            }
            return Self::empty_page_view(cx);
        }

        let target_error = prepared.target_error.clone();
        let target_ready = prepared.target_ready;
        let pending_placeholder_visible = prepared.pending_placeholder_visible;
        let leading_cover_blank = prepared.leading_cover_blank;
        let direction = prepared.direction;
        let display_pages = prepared.display_pages;
        let display_page_ids = display_pages
            .iter()
            .map(|page| page.page)
            .collect::<Vec<_>>();
        if !retained_book_display {
            self.prune_visible_oversize_frames(&display_page_ids, window);
        }

        let has_visible_content = display_pages.iter().any(|page| page.image.is_some());
        if let Some(error) = target_error.as_ref().filter(|_| !retained_book_display) {
            self.clear_canvas_snapshot(window, cx);
            return Self::page_error_view(error, language, cx);
        }
        let display_error = retained_book_display
            .then_some(target_error.as_ref())
            .flatten()
            .cloned();
        if !has_visible_content && let Some(error) = display_error.as_ref() {
            self.clear_canvas_snapshot(window, cx);
            return Self::page_error_view(error, language, cx);
        }

        let page_layout = viewer_pages_layout(
            prepared.viewport,
            &display_pages,
            leading_cover_blank,
            direction,
        );
        let source = if retained_book_display {
            self.retained_book_display
                .as_ref()
                .map(|snapshot| snapshot.source.clone())
        } else {
            self.document.as_ref().map(|document| document.path.clone())
        }
        .unwrap_or_else(|| self.source.clone());
        let range_start = (!retained_book_display)
            .then_some(self.delete_start)
            .flatten();
        let range_end = (!retained_book_display)
            .then_some(self.delete_end)
            .flatten();

        let mut canvas_retained_image_ids = HashSet::new();
        let page_snapshots = display_pages
            .into_iter()
            .map(|resolved| {
                if let Some(image) = resolved.image.as_ref() {
                    canvas_retained_image_ids.insert(image.id.0);
                }
                let upload_key = GpuUploadFailureKey {
                    source: source.clone(),
                    page: resolved.page,
                    image_id: resolved.image.as_ref().map_or(0, |image| image.id.0),
                    open_generation: self.open_generation,
                    viewport: self.target_viewport,
                    signature: resolved.signature.map(|key| key.render_signature),
                    content_revision: resolved.content_revision,
                };
                ViewerCanvasPage {
                    resolved,
                    retrying: self
                        .l1_frames
                        .gpu_upload_failure_attempts
                        .contains_key(&upload_key),
                    terminal_error: self
                        .l1_frames
                        .gpu_upload_terminal_errors
                        .get(&upload_key)
                        .cloned(),
                    upload_key,
                }
            })
            .collect::<Vec<_>>();

        let warmups = if !retained_book_display
            && !self.viewport_transition_active()
            && target_ready
            && !pending_placeholder_visible
        {
            self.warmup_canvas_snapshots(&display_page_ids, &mut canvas_retained_image_ids)
        } else {
            Vec::new()
        };

        let boundary_preview = if retained_book_display {
            None
        } else {
            self.boundary_preview_snapshot(language, prepared.viewport.0, prepared.viewport.1)
        };
        if let Some(preview) = boundary_preview.as_ref() {
            canvas_retained_image_ids.insert(preview.image.id.0);
        }
        let input = ViewerCanvasInput {
            pages: page_snapshots,
            warmups,
            page_layout,
            retained_book_display,
            slideshow_active: !retained_book_display && self.slideshow_active(),
            pending_placeholder_visible,
            display_error,
            language,
            range_start,
            range_end,
            boundary_preview,
        };
        self.canvas
            .update(cx, |canvas, cx| canvas.update_input(input, cx));

        self.canvas_retained_image_ids = canvas_retained_image_ids;
        self.release_pending_frame_images(window);
        self.canvas.clone().into_any_element()
    }

    fn clear_canvas_snapshot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = ViewerCanvasInput::default();
        self.canvas
            .update(cx, |canvas, cx| canvas.update_input(input, cx));

        self.canvas_retained_image_ids.clear();
        self.release_pending_frame_images(window);
    }

    fn empty_page_view(cx: &mut Context<Self>) -> AnyElement {
        div()
            .relative()
            .flex_1()
            .min_h(px(0.))
            .min_w(px(0.))
            .bg(crate::gpui_port::theme::color(
                cx,
                crate::gpui_port::theme::UiColor::Surface,
            ))
            .into_any_element()
    }

    fn page_error_view(error: &str, language: UiLanguage, cx: &mut Context<Self>) -> AnyElement {
        div()
            .relative()
            .flex_1()
            .min_h(px(0.))
            .min_w(px(0.))
            .flex()
            .justify_center()
            .items_center()
            .bg(crate::gpui_port::theme::color(
                cx,
                crate::gpui_port::theme::UiColor::Surface,
            ))
            .text_size(px(16.))
            .text_color(crate::gpui_port::theme::color(
                cx,
                crate::gpui_port::theme::UiColor::Destructive,
            ))
            .child(format!("{}: {error}", tr(language, TextKey::ErrorTitle)))
            .into_any_element()
    }

    fn warmup_canvas_snapshots(
        &self,
        visible_pages: &[u32],
        canvas_retained_image_ids: &mut HashSet<usize>,
    ) -> Vec<ViewerCanvasWarmup> {
        if visible_pages.is_empty()
            || self
                .document
                .as_ref()
                .is_none_or(|document| document.has_visible_animation(visible_pages))
        {
            return Vec::new();
        }
        let source = self
            .document
            .as_ref()
            .map(|document| document.path.clone())
            .unwrap_or_else(|| self.source.clone());
        let mut warmups = Vec::new();
        for (frame_key, image) in self.l1_frames.warmup_frames.iter() {
            if self
                .l1_frames
                .painted_warmup_image_ids
                .contains(&image.id.0)
            {
                continue;
            }
            let upload_key = GpuUploadFailureKey {
                source: source.clone(),
                page: frame_key.page,
                image_id: image.id.0,
                open_generation: self.open_generation,
                viewport: self.target_viewport,
                signature: Some(frame_key.render_signature),
                content_revision: self
                    .l1_frames
                    .warmup_frame_revision
                    .get(frame_key)
                    .map(|revision| revision.content_revision),
            };
            canvas_retained_image_ids.insert(image.id.0);
            warmups.push(ViewerCanvasWarmup {
                page: frame_key.page,
                image: image.clone(),
                key: *frame_key,
                revision: self.l1_frames.warmup_frame_revision.get(frame_key).copied(),
                retrying: self
                    .l1_frames
                    .gpu_upload_failure_attempts
                    .contains_key(&upload_key),
                terminal_error: self
                    .l1_frames
                    .gpu_upload_terminal_errors
                    .contains_key(&upload_key),
                upload_key,
            });
        }
        warmups
    }

    fn boundary_preview_snapshot(
        &self,
        language: UiLanguage,
        width: u32,
        height: u32,
    ) -> Option<BoundaryPreviewSnapshot> {
        let allow_book_navigation = self.has_library_capabilities();
        if !self.document.as_ref().is_some_and(|document| {
            document.boundary_preview_visible(allow_book_navigation, self.current_fullscreen)
        }) {
            return None;
        }
        let (direction, request_id, path) = self.document.as_ref().and_then(|document| {
            let view = document.boundary_preview_ready_view()?;
            Some((
                view.direction,
                document.boundary_preview_request_id()?,
                view.book.path.to_path_buf(),
            ))
        })?;
        let (_, _, image) =
            self.boundary_preview_rendered
                .as_ref()
                .filter(|(rendered_id, rendered_path, _)| {
                    *rendered_id == request_id && rendered_path == &path
                })?;
        let label = if direction == BoundaryPreviewDirection::Previous {
            tr(language, TextKey::PreviousBook)
        } else {
            tr(language, TextKey::NextBook)
        }
        .to_owned();
        let title = self
            .boundary_preview_title
            .as_ref()
            .filter(|(title_request_id, _)| *title_request_id == request_id)
            .map(|(_, title)| title.clone())
            .unwrap_or_else(|| {
                path.file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            });
        let place_right = self.document.as_ref().is_some_and(|document| {
            (direction == BoundaryPreviewDirection::Previous
                && document.direction == ReadingDirection::RightToLeft)
                || (direction == BoundaryPreviewDirection::Next
                    && document.direction == ReadingDirection::LeftToRight)
        });
        let thumb_height = self.app_settings.thumb_h();
        let thumb_scale = if thumb_height > 0. {
            ((height as f32 * 0.5) / thumb_height).min(1.)
        } else {
            1.
        };
        let thumb_width = self.app_settings.thumb_w() * thumb_scale;
        let thumb_height = thumb_height * thumb_scale;
        let hud_font_size = self.app_settings.library_hud_font_size();
        let line_height = (hud_font_size + 2.).max(14.);
        let title_height = line_height * 3. + 6.;
        let card_width = thumb_width + 16.;
        let card_height = 24. + 8. + thumb_height + 6. + title_height + 8.;
        let area_width = width as f32;
        let raw_x = if place_right {
            area_width - 18. - card_width
        } else {
            18.
        };
        let card_x = if area_width >= card_width + 12. {
            raw_x.clamp(6., area_width - card_width - 6.)
        } else {
            raw_x.clamp(0., (area_width - card_width).max(0.))
        };
        let area_height = height as f32;
        let card_y =
            ((area_height - card_height) * 0.5).clamp(0., (area_height - card_height).max(0.));
        Some(BoundaryPreviewSnapshot {
            direction,
            image: image.clone(),
            label,
            title,
            card_x,
            card_y,
            card_width,
            card_height,
            thumb_width,
            thumb_height,
            title_height,
            hud_font_size,
            line_height,
        })
    }

    pub(super) fn current_boundary_preview_direction(&self) -> Option<BoundaryPreviewDirection> {
        let document = self.document.as_ref()?;
        let view = document.boundary_preview_ready_view()?;
        let request_id = document.boundary_preview_request_id()?;
        let path = view.book.path.to_path_buf();
        self.boundary_preview_rendered
            .as_ref()
            .filter(|(rendered_id, rendered_path, _)| {
                *rendered_id == request_id && *rendered_path == path
            })
            .map(|_| view.direction)
    }
}
