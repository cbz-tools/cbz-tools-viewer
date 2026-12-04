use super::*;
impl LibraryWindow {
    fn history_save_decision_pending(&self) -> bool {
        matches!(
            self.pending_confirmation.as_deref(),
            Some(LibraryConfirmation::AddedHistorySaveFailed)
        )
    }

    pub(super) fn schedule_added_history_save(&mut self, cx: &mut Context<Self>) {
        if self.history_save_decision_pending()
            || self.added_history_save_running
            || (!self.added_history_store.has_pending_save()
                && !self.added_history_store.has_external_change())
        {
            return;
        }
        self.added_history_save_running = true;
        self.added_history_save_failed = false;
        self.added_history_failed_stamp = None;
        let weak = cx.entity().downgrade();
        let window_handle = self.window_handle;
        cx.spawn(async move |_, cx: &mut AsyncApp| {
            enum SaveStep {
                Continue,
                CloseWindow,
                Stop,
            }

            loop {
                let snapshot = weak
                    .update(cx, |this, _| this.added_history_store.save_snapshot())
                    .ok()
                    .flatten();
                let Some(snapshot) = snapshot else {
                    let step = weak
                        .update(cx, |this, _| {
                            this.added_history_save_running = false;
                            if std::mem::take(&mut this.close_after_added_history_save)
                                && !this.added_history_store.has_pending_save()
                            {
                                SaveStep::CloseWindow
                            } else {
                                SaveStep::Stop
                            }
                        })
                        .ok();
                    match step {
                        Some(SaveStep::Continue) => continue,
                        Some(SaveStep::CloseWindow) => {
                            let _ = cx.update_window(window_handle, |_, window, app| {
                                crate::platform::close_window(window, app);
                            });
                        }
                        Some(SaveStep::Stop) | None => {}
                    }
                    break;
                };

                let attempted_revision = snapshot.revision();
                let result = cx
                    .background_executor()
                    .spawn(async move { snapshot.persist() })
                    .await;
                let step = weak
                    .update(cx, |this, cx| {
                        let changed = match result {
                            Ok(AddedHistorySaveOutcome::Saved {
                                operation_ids,
                                entries,
                                stamp,
                            }) => this.added_history_store.complete_save(
                                &operation_ids,
                                entries,
                                stamp,
                            ),
                            Ok(AddedHistorySaveOutcome::Reloaded { entries, stamp }) => {
                                this.added_history_store.complete_reload(entries, stamp)
                            }
                            Err(error) => {
                                tracing::warn!(%error, "failed to synchronize added history");
                                let has_unsaved_operations =
                                    this.added_history_store.has_pending_save();
                                let was_closing =
                                    std::mem::take(&mut this.close_after_added_history_save);
                                this.added_history_save_running = false;
                                this.added_history_save_failed = true;
                                this.added_history_failed_stamp =
                                    Some(this.added_history_store.current_stamp_state());
                                if has_unsaved_operations {
                                    this.status = format!(
                                        "Failed to save Added History at operation {attempted_revision}: {error}. Changes remain unsaved."
                                    );
                                    if was_closing {
                                        this.open_library_confirmation(LibraryConfirmation::AddedHistorySaveFailed, cx);
                                    }
                                } else {
                                    this.status = format!(
                                        "Failed to reload Added History: {error}. The current view is unchanged."
                                    );
                                }
                                cx.notify();
                                return if was_closing && !has_unsaved_operations {
                                    SaveStep::CloseWindow
                                } else {
                                    SaveStep::Stop
                                };
                            }
                        };
                        if changed {
                            this.invalidate_added_history_cache();
                            cx.notify();
                        }
                        this.added_history_save_failed = false;
                        this.added_history_failed_stamp = None;
                        if this.added_history_store.has_pending_save() {
                            SaveStep::Continue
                        } else {
                            this.added_history_save_running = false;
                            if std::mem::take(&mut this.close_after_added_history_save) {
                                SaveStep::CloseWindow
                            } else {
                                SaveStep::Stop
                            }
                        }
                    })
                    .ok();
                match step {
                    Some(SaveStep::Continue) => continue,
                    Some(SaveStep::CloseWindow) => {
                        let _ = cx.update_window(window_handle, |_, window, app| {
                            crate::platform::close_window(window, app);
                        });
                    }
                    Some(SaveStep::Stop) | None => {}
                }
                break;
            }
        })
        .detach();
    }

    pub(super) fn reload_added_history_if_changed(&mut self, cx: &mut Context<Self>) -> bool {
        if self.history_save_decision_pending() {
            return false;
        }
        if self.added_history_save_failed {
            let current_stamp = self.added_history_store.current_stamp_state();
            if self.added_history_failed_stamp == Some(current_stamp) {
                return false;
            }
            self.added_history_save_failed = false;
            self.added_history_failed_stamp = None;
        }
        if !self.added_history_save_running
            && (self.added_history_store.has_pending_save()
                || self.added_history_store.has_external_change())
        {
            self.schedule_added_history_save(cx);
        }
        false
    }

    pub(super) fn retry_added_history_save_and_close(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.added_history_save_failed = false;
        self.added_history_failed_stamp = None;
        self.close_after_added_history_save = true;
        self.schedule_added_history_save(cx);
        if !self.added_history_save_running {
            crate::platform::close_window(window, cx);
        }
        cx.notify();
    }

    pub(super) fn discard_added_history_and_close(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.added_history_store.discard_pending_save();
        self.close_after_added_history_save = false;
        self.added_history_save_failed = false;
        self.added_history_failed_stamp = None;
        crate::platform::close_window(window, cx);
        cx.notify();
    }

    pub(super) fn refresh_added_history_cache(&mut self, cx: &mut Context<Self>) {
        self.reload_added_history_if_changed(cx);
        if self.loaded_added_history_revision == Some(self.added_history_revision) {
            return;
        }
        self.added_history_entries = self.added_history_store.entries().iter().cloned().collect();
        self.loaded_added_history_revision = Some(self.added_history_revision);
    }

    pub(super) fn invalidate_added_history_cache(&mut self) {
        self.added_history_revision = self.added_history_revision.wrapping_add(1);
    }

    pub(super) fn ensure_history_list_cache(
        &mut self,
        view: HistoryView,
        today: NaiveDate,
        language: UiLanguage,
        cx: &mut Context<Self>,
    ) {
        if view == HistoryView::Added {
            self.refresh_added_history_cache(cx);
        }
        self.refresh_history_work_path_index();
        let key = HistoryListCacheKey {
            view,
            entries_revision: self.model.entries_revision(),
            history_revision: if view == HistoryView::Read {
                self.model.history_revision()
            } else {
                0
            },
            added_history_revision: if view == HistoryView::Added {
                self.added_history_revision
            } else {
                0
            },
            display_metadata_revision: self.model.display_metadata_revision(),
            language,
            today,
        };
        if self
            .history_list_cache
            .as_ref()
            .is_some_and(|cache| cache.key == key)
        {
            return;
        }

        let history = match view {
            HistoryView::Read => self.model.session.history.iter().cloned().collect(),
            HistoryView::Added => self.added_history_entries.clone(),
        };
        let mut items = Vec::with_capacity(history.len().saturating_mul(2));
        let mut previous_date = None;
        for entry in history {
            let path = entry.path.clone();
            let path_key = normalized_history_path(&path, &entry.normalized_path);
            let Some(source) = self
                .history_work_path_index
                .get(&path_key)
                .and_then(|index| self.model.entries.get(*index))
                .cloned()
            else {
                continue;
            };
            let date = Local
                .timestamp_millis_opt(entry.opened_at_ms as i64)
                .single()
                .unwrap_or_else(Local::now)
                .date_naive();
            if previous_date != Some(date) {
                let label = match (today - date).num_days() {
                    0 => tr(language, TextKey::Today).to_owned(),
                    1 => tr(language, TextKey::Yesterday).to_owned(),
                    _ => crate::gpui_port::i18n::format_history_date(language, date),
                };
                items.push(HistoryListItem::DateHeader(label));
                previous_date = Some(date);
            }
            let title = path
                .file_stem()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_else(|| path.to_string_lossy().to_string());
            let source_exists = path.exists();
            let thumbnail_key = history_thumbnail_cache_key(&entry, Some(&source), source_exists);
            let reading_label = card_reading_label(
                &self
                    .model
                    .book_settings
                    .get(book_settings_path_ref(source.path())),
                language,
            );
            items.push(HistoryListItem::Entry(Box::new(HistoryListEntry {
                source_exists,
                history: entry,
                source,
                title,
                thumbnail_key,
                reading_label,
            })));
        }
        let mut row_offsets = Vec::with_capacity(items.len().saturating_add(1));
        row_offsets.push(0.0_f32);
        for item in &items {
            let height = match item {
                HistoryListItem::DateHeader(_) => HISTORY_DATE_HEADER_HEIGHT,
                HistoryListItem::Entry(_) => HISTORY_ROW_HEIGHT,
            };
            row_offsets.push(row_offsets.last().copied().unwrap_or_default() + height);
        }
        let row_sizes = Rc::new(
            row_offsets
                .windows(2)
                .map(|offsets| size(px(1.), px(offsets[1] - offsets[0])))
                .collect(),
        );
        self.history_list_cache = Some(HistoryListCache {
            key,
            items: Rc::new(items),
            row_sizes,
            row_offsets: Rc::new(row_offsets),
        });
    }

    pub(super) fn history_demand_key(
        &self,
        view: HistoryView,
        today: NaiveDate,
        language: UiLanguage,
    ) -> HistoryDemandKey {
        HistoryDemandKey {
            list: HistoryListCacheKey {
                view,
                entries_revision: self.model.entries_revision(),
                history_revision: if view == HistoryView::Read {
                    self.model.history_revision()
                } else {
                    0
                },
                added_history_revision: if view == HistoryView::Added {
                    self.added_history_revision
                } else {
                    0
                },
                display_metadata_revision: self.model.display_metadata_revision(),
                language,
                today,
            },
            cache_revision: self.history_cache_revision,
            scroll_y: (-(self.history_scroll.offset().y / px(1.)))
                .max(0.0)
                .to_bits(),
            viewport_height: self
                .history_viewport_height
                .unwrap_or(0.0)
                .max(0.0)
                .to_bits(),
        }
    }

    pub(super) fn publish_history_presentation_input(
        &mut self,
        pane_width: f32,
        cx: &mut Context<Self>,
    ) {
        let view = self.model.session.history_view;
        let today = Local::now().date_naive();
        let language = self.app_settings.ui_language;
        let displayed = self.model.session.left_pane_visible
            && self.model.session.left_pane_tab == LeftPaneTab::History;
        if !displayed {
            self.history_entity
                .update(cx, |history, cx| history.hide(cx));
            return;
        }
        self.ensure_history_list_cache(view, today, language, cx);

        let viewport_height = self.history_viewport_height.unwrap_or(0.0).max(0.0);
        let scroll_y = (-(self.history_scroll.offset().y / px(1.))).max(0.0);
        let mut images = HashMap::new();
        if displayed && let Some(cache) = self.history_list_cache.as_ref() {
            let range = history_prefetch_range(cache, scroll_y, viewport_height);
            for item in &cache.items[range] {
                if let HistoryListItem::Entry(row) = item
                    && let Some(key) = row.thumbnail_key.as_ref()
                    && let Some(image) = self.thumbnail_store.history_image(key)
                {
                    images.insert(key.clone(), image);
                }
            }
        }

        let (items, row_sizes) = self
            .history_list_cache
            .as_ref()
            .map(|cache| (Rc::clone(&cache.items), Rc::clone(&cache.row_sizes)))
            .unwrap_or_else(|| (Rc::new(Vec::new()), Rc::new(Vec::new())));
        let input = library_history_entity::LibraryHistoryInput {
            view,
            items,
            row_sizes,
            images,
            language,
            displayed,
            pane_width_bits: pane_width.to_bits(),
            hud_font_size_bits: self.app_settings.library_hud_font_size().to_bits(),
            hud_style: self.app_settings.library_hud_style,
            theme_revision: self.history_theme_revision,
            image_revision: self.thumbnail_store.history_image_revision(),
            viewport_height_bits: viewport_height.to_bits(),
        };
        self.history_entity
            .update(cx, |history, cx| history.update_input(input, cx));
    }

    pub(super) fn update_history_viewport(&mut self, height: f32, cx: &mut Context<Self>) {
        if !height.is_finite() || height < 0.0 {
            return;
        }
        let previous = self.history_viewport_height;
        if previous.is_some_and(|previous| (previous - height).abs() <= 0.5) {
            return;
        }
        self.history_viewport_height = Some(height);
        self.history_demand_key = None;
        cx.notify();
        if self.model.session.left_pane_visible
            && self.model.session.left_pane_tab == LeftPaneTab::History
        {
            self.schedule_history_reconcile(
                self.model.session.history_view,
                Local::now().date_naive(),
                self.app_settings.ui_language,
                cx,
            );
        }
    }

    pub(super) fn schedule_history_reconcile(
        &mut self,
        view: HistoryView,
        today: NaiveDate,
        language: UiLanguage,
        cx: &mut Context<Self>,
    ) {
        if !self.model.session.left_pane_visible
            || self.model.session.left_pane_tab != LeftPaneTab::History
        {
            return;
        }
        let demand_key = self.history_demand_key(view, today, language);
        if self.history_demand_key == Some(demand_key) || self.history_reconcile_scheduled {
            return;
        }
        self.history_reconcile_scheduled = true;
        let generation = self.history_reconcile_generation;
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx: &mut AsyncApp| {
            let _ = weak.update(cx, |this, cx| {
                if this.history_reconcile_generation != generation {
                    return;
                }
                this.history_reconcile_scheduled = false;
                if !this.model.session.left_pane_visible
                    || this.model.session.left_pane_tab != LeftPaneTab::History
                {
                    this.history_demand_key = None;
                    return;
                }
                let view = this.model.session.history_view;
                let today = Local::now().date_naive();
                let language = this.app_settings.ui_language;
                this.ensure_history_list_cache(view, today, language, cx);
                let viewport_height = this.history_viewport_height.unwrap_or(0.0).max(0.0);
                let viewport_start = (-(this.history_scroll.offset().y / px(1.))).max(0.0);
                let mut thumbnail_requests = Vec::new();
                if let Some(cache) = this.history_list_cache.as_ref() {
                    let range = history_prefetch_range(cache, viewport_start, viewport_height);
                    for item in &cache.items[range] {
                        if let HistoryListItem::Entry(row) = item {
                            thumbnail_requests.push((
                                row.history.clone(),
                                row.source.clone(),
                                row.source_exists,
                            ));
                        }
                    }
                }
                for (history, source, exists) in thumbnail_requests {
                    this.history_thumbnail(&history, Some(&source), exists, cx);
                }
                this.history_demand_key = Some(this.history_demand_key(view, today, language));
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn refresh_history_work_path_index(&mut self) {
        let revision = self.model.entries_revision();
        if self.history_work_path_revision == Some(revision) {
            return;
        }

        self.history_work_path_index.clear();
        for (index, source) in self.model.entries.iter().enumerate() {
            if source.thumb_id().is_some() {
                self.history_work_path_index
                    .entry(crate::util::path_eq::normalize_path_for_selection(
                        source.path(),
                    ))
                    .or_insert(index);
            }
        }
        self.history_work_path_revision = Some(revision);
    }

    pub(super) fn history_thumbnail(
        &mut self,
        history: &HistoryEntry,
        current_entry: Option<&LibraryEntry>,
        exists: bool,
        cx: &mut Context<Self>,
    ) -> Option<Arc<RenderImage>> {
        let metadata = current_entry.map(|entry| (entry.size(), Some(entry.modified())));
        let disk_metadata = std::fs::metadata(&history.path).ok();
        let file_size = metadata
            .as_ref()
            .map(|(size, _)| *size)
            .or(history.file_size)
            .or_else(|| disk_metadata.as_ref().map(std::fs::Metadata::len))?;
        let modified = metadata
            .and_then(|(_, modified)| modified)
            .or_else(|| {
                history
                    .modified_unix_ns
                    .and_then(crate::session::unix_ns_to_system_time)
            })
            .or_else(|| disk_metadata.and_then(|meta| meta.modified().ok()));
        let key = history_thumbnail_cache_key(history, current_entry, exists)?;
        if let Some(image) = self.thumbnail_store.history_image(&key) {
            return Some(image);
        }
        let normalized_path = if history.normalized_path.is_empty() {
            crate::util::path_eq::normalize_path_for_selection(&history.path)
        } else {
            history.normalized_path.clone()
        };
        let (attempt, generation) = self.thumbnail_store.begin_history_thumbnail_load(
            &key,
            &normalized_path,
            Instant::now(),
        )?;
        let id = current_entry
            .and_then(LibraryEntry::thumb_id)
            .unwrap_or_else(|| BookId::from_path(&history.path));
        cx.spawn(async move |weak: WeakEntity<Self>, cx: &mut AsyncApp| {
            let key_for_load = key.clone();
            let path_for_load = normalized_path.clone();
            let image = cx
                .background_spawn(async move {
                    let cache = crate::infra::cache::open_thumb_cache()?;
                    let bytes = cache.get_thumb(&id, file_size, modified)?;
                    let mut decoded = crate::infra::image::decode::decode_webp(&bytes).ok()?;
                    if !exists {
                        for pixel in decoded.pixels.as_chunks_mut::<4>().0 {
                            for channel in &mut pixel[..3] {
                                *channel = ((*channel as u16 * 110 + 127) / 255) as u8;
                            }
                        }
                    }
                    let frame = gpui_frame(decoded, 0).ok()?;
                    Some(Arc::new(RenderImage::new(vec![frame])))
                })
                .await;
            let retry_weak = weak.clone();
            let retry_at = weak.update(cx, |this, cx| {
                if !this
                    .thumbnail_store
                    .history_thumbnail_generation_is_current(&path_for_load, generation)
                {
                    // The invalidating path already cleared its reservation.
                    // A stale worker must not remove a newer request for the
                    // same cache key.
                    this.history_demand_key = None;
                    if this.model.session.left_pane_tab == LeftPaneTab::History {
                        this.schedule_history_reconcile(
                            this.model.session.history_view,
                            Local::now().date_naive(),
                            this.app_settings.ui_language,
                            cx,
                        );
                    }
                    cx.notify();
                    return None;
                }
                if let Some(image) = image {
                    this.cache_history_thumbnail(key_for_load, image, cx);
                    this.thumbnail_store.record_history_thumbnail_success(&key);
                    cx.notify();
                    None
                } else {
                    let retry_at = this
                        .thumbnail_store
                        .record_history_thumbnail_failure(&key, attempt);
                    cx.notify();
                    retry_at
                }
            });
            if let Ok(Some(retry_at)) = retry_at {
                let delay = retry_at.saturating_duration_since(Instant::now());
                let retry_key = key.clone();
                let retry_path = normalized_path.clone();
                cx.background_executor().timer(delay).await;
                let _ = retry_weak.update(cx, |this, cx| {
                    if this.thumbnail_store.history_thumbnail_retry_is_due(
                        &retry_key,
                        &retry_path,
                        generation,
                        retry_at,
                    ) {
                        this.history_demand_key = None;
                        if this.model.session.left_pane_tab == LeftPaneTab::History {
                            this.schedule_history_reconcile(
                                this.model.session.history_view,
                                Local::now().date_naive(),
                                this.app_settings.ui_language,
                                cx,
                            );
                        }
                    }
                });
            }
        })
        .detach();
        None
    }
}

pub(super) fn history_prefetch_range(
    cache: &HistoryListCache,
    viewport_start: f32,
    viewport_height: f32,
) -> std::ops::Range<usize> {
    let viewport_start = if viewport_start.is_finite() {
        viewport_start.max(0.0)
    } else {
        0.0
    };
    let viewport_height = if viewport_height.is_finite() {
        viewport_height.max(0.0)
    } else {
        0.0
    };
    let viewport_end = viewport_start + viewport_height * 2.0;
    let viewport_prefetch_start = (viewport_start - viewport_height).max(0.0);
    let item_count = cache.items.len();
    let offsets = cache.row_offsets.as_ref();
    let first = offsets
        .partition_point(|offset| *offset < viewport_prefetch_start)
        .saturating_sub(1)
        .min(item_count);
    let end = offsets
        .partition_point(|offset| *offset <= viewport_end)
        .min(item_count);
    first.min(end)..end
}
