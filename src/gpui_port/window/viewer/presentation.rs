use super::*;

fn progress_visual_value_for_page(page: u32, page_count: u32, direction: ReadingDirection) -> f32 {
    let max_page = page_count.saturating_sub(1);
    let denominator = max_page.max(1) as f32;
    let value = page.min(max_page) as f32 / denominator * 1000.;
    if direction == ReadingDirection::RightToLeft {
        1000. - value
    } else {
        value
    }
}

impl ViewerWindow {
    /// Publish child presentation snapshots from coordinator state changes.
    /// This runs from the coordinator's GPUI notification effect, before a window draw starts.
    pub(super) fn publish_presentation_inputs(&mut self, window: &mut Window, cx: &mut App) {
        self.publish_presentation_inputs_from(window, cx);
    }

    pub(super) fn publish_presentation_inputs_from(&mut self, window: &mut Window, cx: &mut App) {
        let (fullscreen, _, _, overlay_visible) = self.presentation_window_state(window);

        let retained_book_display = self.retained_book_display.is_some();
        let retained_snapshot = if retained_book_display {
            self.retained_book_display.as_ref()
        } else {
            self.last_display_snapshot.as_ref()
        };
        let display_path = retained_snapshot
            .map(|snapshot| snapshot.source.clone())
            .or_else(|| self.document.as_ref().map(|document| document.path.clone()))
            .unwrap_or_else(|| self.source.clone());
        let title = display_path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let language = self.app_settings.ui_language;

        let header_input = self.header_presentation_input(title, retained_snapshot, language);
        self.header
            .update(cx, |header, cx| header.update_input(header_input, cx));

        let progress_input = self.progress_row_presentation_input(
            fullscreen,
            overlay_visible,
            retained_book_display,
            retained_snapshot,
            language,
            cx,
        );
        let toolbar_input = self.toolbar_presentation_input(&display_path, fullscreen, language);

        let dialogs_input = self.dialogs_input(&display_path, language, window);
        self.dialogs.update(cx, |dialogs, cx| {
            dialogs.update_input(dialogs_input.clone(), cx)
        });
        let viewer_focus = self.focus.clone();
        self.dialogs.update(cx, |dialogs, cx| {
            dialogs.sync_focus(window, &viewer_focus, &dialogs_input, cx)
        });
        let help_input = self.help_input(fullscreen, retained_snapshot, retained_book_display);
        self.help_visible = help_input.visible;
        self.help
            .update(cx, |help, cx| help.update_input(help_input, cx));

        self.toolbar
            .update(cx, |toolbar, cx| toolbar.update_input(toolbar_input, cx));

        self.progress_row
            .update(cx, |row, cx| row.update_input(progress_input, window, cx));
    }

    fn header_presentation_input(
        &self,
        title: String,
        retained_snapshot: Option<&ViewerDisplaySnapshot>,
        language: UiLanguage,
    ) -> ViewerHeaderInput {
        let (book_title, page_title) = retained_snapshot
            .map(|snapshot| (snapshot.book_title.clone(), snapshot.page_title.clone()))
            .or_else(|| {
                self.document.as_ref().map(|document| {
                    let book_name = document
                        .path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned();
                    let page_title = document.displayed_current.and_then(|displayed_page| {
                        document.toolbar_title(displayed_page, tr(language, TextKey::BlankPage))
                    });
                    (book_name, page_title)
                })
            })
            .unwrap_or_else(|| (title.clone(), None));
        ViewerHeaderInput {
            book_title,
            page_title,
        }
    }

    fn progress_row_presentation_input(
        &self,
        fullscreen: bool,
        overlay_visible: bool,
        retained_book_display: bool,
        retained_snapshot: Option<&ViewerDisplaySnapshot>,
        language: UiLanguage,
        cx: &App,
    ) -> ViewerProgressRowInput {
        let retained_page_count = retained_book_display
            .then_some(self.retained_book_display.as_ref())
            .flatten()
            .map(|snapshot| snapshot.page_count);
        let progress_page_count = retained_snapshot
            .map(|snapshot| snapshot.page_count)
            .or_else(|| self.document.as_ref().map(|document| document.page_count))
            .unwrap_or_else(|| self.progress_row.read(cx).page_count());
        let progress_value = self.progress_row.read(cx).progress_value(cx);
        let retained_progress_snapshot =
            retained_book_display.then_some(retained_snapshot).flatten();
        let current = retained_progress_snapshot
            .map(|snapshot| {
                let page_label = if snapshot.leading_cover_blank && snapshot.page_count > 1 {
                    "1-2".to_owned()
                } else {
                    match (
                        snapshot.pages.iter().map(|page| page.page).min(),
                        snapshot.pages.iter().map(|page| page.page).max(),
                    ) {
                        (Some(first), Some(last)) if first != last => {
                            format!("{}-{}", first + 1, last + 1)
                        }
                        (Some(page), _) => (page + 1).to_string(),
                        _ => "…".to_owned(),
                    }
                };
                format_page_count_label(language, &page_label, snapshot.page_count)
            })
            .or_else(|| {
                self.document.as_ref().map(|document| {
                    if self.pending_placeholder_visible && document.page_count > 0 {
                        let page = if self.progress_dragging {
                            progress_physical_page(document, progress_value)
                        } else {
                            document.current
                        };
                        format_page_count_label(
                            language,
                            &(page + 1).to_string(),
                            document.page_count,
                        )
                    } else if document.displayed_current != Some(document.current) {
                        viewer_page_label(document, document.current, language)
                    } else if let Some(displayed_page) = document.displayed_current {
                        viewer_page_label(document, displayed_page, language)
                    } else {
                        "…".to_owned()
                    }
                })
            })
            .unwrap_or_else(|| "…".to_owned());
        let progress_visible_pages = if retained_book_display {
            retained_snapshot
                .map(|snapshot| snapshot.pages.iter().map(|page| page.page).collect())
                .unwrap_or_default()
        } else {
            self.document
                .as_ref()
                .map(ViewerDocument::visible_pages)
                .unwrap_or_default()
        };
        let progress_direction = if retained_book_display {
            retained_snapshot
                .map(|snapshot| snapshot.direction)
                .unwrap_or(ReadingDirection::LeftToRight)
        } else {
            self.document
                .as_ref()
                .map(|document| document.direction)
                .unwrap_or(ReadingDirection::LeftToRight)
        };
        let progress_visible_current = if retained_book_display {
            retained_snapshot
                .map(|snapshot| snapshot.displayed_page)
                .unwrap_or_default()
        } else {
            self.document
                .as_ref()
                .map(ViewerDocument::visible_current)
                .unwrap_or_default()
        };
        let current_page_count = retained_page_count
            .or_else(|| self.document.as_ref().map(|document| document.page_count))
            .unwrap_or(0);
        let current_page_color = if current_page_count > 1 {
            crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Foreground)
        } else {
            crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::MutedForeground)
        };
        let progress_target_value = if retained_book_display {
            retained_snapshot.map_or(0., |snapshot| {
                progress_visual_value_for_page(
                    snapshot.displayed_page,
                    snapshot.page_count,
                    snapshot.direction,
                )
            })
        } else if let Some(document) = self
            .document
            .as_ref()
            .filter(|document| document.page_count > 0)
        {
            progress_visual_value_for_page(
                document.current,
                document.page_count,
                document.direction,
            )
        } else {
            progress_value
        };
        let navigation_target_page = (!retained_book_display)
            .then(|| self.document.as_ref().map(|document| document.current))
            .flatten();
        let navigation_target_failed = (!retained_book_display)
            && self
                .document
                .as_ref()
                .is_some_and(ViewerDocument::current_view_has_error);
        ViewerProgressRowInput {
            open_attempt_id: self.open_attempt_id,
            fullscreen,
            overlay_visible,
            seek_enabled: !retained_book_display,
            current,
            progress_value: progress_target_value,
            current_page_color,
            language,
            page_count: progress_page_count,
            visible_pages: progress_visible_pages,
            visible_current: progress_visible_current,
            direction: progress_direction,
            has_document: self.document.is_some() || retained_progress_snapshot.is_some(),
            delete_start: retained_progress_snapshot
                .map_or(self.delete_start, |snapshot| snapshot.delete_start),
            delete_end: retained_progress_snapshot
                .map_or(self.delete_end, |snapshot| snapshot.delete_end),
            navigation_target_page,
            navigation_target_failed,
        }
    }

    fn toolbar_presentation_input(
        &self,
        display_path: &Path,
        fullscreen: bool,
        language: UiLanguage,
    ) -> ViewerToolbarInput {
        let retained_book_display = self.retained_book_display.is_some();
        let retained_header_snapshot = retained_book_display
            .then_some(self.retained_book_display.as_ref())
            .flatten();
        let retained_library_actions_available =
            retained_header_snapshot.map(|snapshot| snapshot.library_actions_available);
        let retained_favorite_state =
            retained_header_snapshot.map(|snapshot| snapshot.favorite_state);
        let retained_favorite_pending =
            retained_header_snapshot.map(|snapshot| snapshot.favorite_pending);
        let retained_spread_setting =
            retained_header_snapshot.map(|snapshot| snapshot.spread_setting.clone());
        let retained_cover_blank = retained_header_snapshot.map(|snapshot| snapshot.cover_blank);
        let retained_direction_override =
            retained_header_snapshot.map(|snapshot| snapshot.reading_direction_override);
        let retained_global_direction =
            retained_header_snapshot.map(|snapshot| snapshot.global_reading_direction);
        let retained_quality_override =
            retained_header_snapshot.map(|snapshot| snapshot.quality_override);
        let retained_slideshow_active =
            retained_header_snapshot.map(|snapshot| snapshot.slideshow_active);
        let retained_slideshow_interval =
            retained_header_snapshot.map(|snapshot| snapshot.slideshow_interval_secs);
        let show_library_actions =
            retained_library_actions_available.unwrap_or_else(|| self.has_library_capabilities());
        let display_spread_setting = retained_spread_setting.or_else(|| {
            self.document
                .as_ref()
                .map(|document| document.spread_setting.clone())
        });
        let spread = match display_spread_setting.as_ref() {
            Some(SpreadMode::Auto) => tr(language, TextKey::DisplayModeAuto),
            Some(SpreadMode::Single) => tr(language, TextKey::DisplayModeSingle),
            Some(SpreadMode::Spread) => tr(language, TextKey::DisplayModeSpread),
            None => "AUTO",
        };
        let interaction_blocked = self.delete_book_dialog_open || self.page_range_dialog_open;
        let (live_favorite_state, live_favorite_pending) =
            self.favorite_state_for_path(display_path);
        let favorite_state_for_ui = retained_favorite_state.unwrap_or(live_favorite_state);
        let favorite_pending = retained_favorite_pending.unwrap_or(live_favorite_pending);
        let direction_global =
            retained_global_direction.unwrap_or(self.app_settings.reading_direction);
        let direction_override = retained_direction_override.unwrap_or_else(|| {
            self.document
                .as_ref()
                .and_then(|document| self.settings.get(&document.path).reading_direction_override)
        });
        let direction_global_label = tr(
            language,
            match direction_global {
                ReadingDirection::RightToLeft => TextKey::RightOpen,
                ReadingDirection::LeftToRight => TextKey::LeftOpen,
            },
        );
        let direction_default_label = format!(
            "{}（{}）",
            tr(language, TextKey::DefaultLabel),
            direction_global_label,
        );
        let direction_is_default =
            direction_override.is_none() || direction_override == Some(direction_global);
        let direction_button_label = direction_override
            .filter(|direction| *direction != direction_global)
            .map(|direction| {
                format!(
                    "{}（{}）",
                    tr(language, TextKey::BookSpecificSetting),
                    tr(
                        language,
                        match direction {
                            ReadingDirection::RightToLeft => TextKey::RightOpen,
                            ReadingDirection::LeftToRight => TextKey::LeftOpen,
                        },
                    ),
                )
            })
            .unwrap_or_else(|| direction_default_label.clone());
        let effective_direction = direction_override.unwrap_or(direction_global);
        let opposite_direction = match direction_global {
            ReadingDirection::RightToLeft => ReadingDirection::LeftToRight,
            ReadingDirection::LeftToRight => ReadingDirection::RightToLeft,
        };
        let opposite_direction_label = tr(
            language,
            match opposite_direction {
                ReadingDirection::RightToLeft => TextKey::RightOpen,
                ReadingDirection::LeftToRight => TextKey::LeftOpen,
            },
        )
        .to_owned();
        let quality_override = retained_quality_override.unwrap_or_else(|| {
            self.document
                .as_ref()
                .and_then(|document| self.settings.get(&document.path).quality_override)
        });
        let external_buttons = enabled_external_tool_indices(&self.app_settings)
            .into_iter()
            .map(|index| {
                let queued_count = self
                    .external_queue
                    .iter()
                    .filter(|request| request.tool_index == index)
                    .count();
                let running_count = usize::from(
                    self.external_active
                        .as_ref()
                        .is_some_and(|request| request.tool_index == index),
                );
                let active_count = queued_count + running_count;
                let name = self.app_settings.external_tools[index].name.clone();
                let label = match active_count {
                    0 | 1 => self.app_settings.external_tools[index]
                        .shortcut
                        .as_char()
                        .to_string(),
                    2..=9 => active_count.to_string(),
                    _ => "9+".to_owned(),
                };
                let running = active_count >= 2
                    || self.external_active.as_ref().is_some_and(|request| {
                        request.tool_index == index && request.target_path.as_path() == display_path
                    });
                let feedback_state = self.external_feedback.as_ref().and_then(|feedback| {
                    if feedback.tool_index != index || feedback.path.as_path() != display_path {
                        None
                    } else if feedback.succeeded {
                        feedback
                            .success_until
                            .filter(|until| Instant::now() < *until)
                            .map(|_| 2)
                    } else {
                        Some(3)
                    }
                });
                ExternalToolButtonInput {
                    index,
                    name,
                    label,
                    state: if running {
                        1
                    } else {
                        feedback_state.unwrap_or(0)
                    },
                }
            })
            .collect::<Vec<_>>();
        ViewerToolbarInput {
            language,
            fullscreen,
            windowed_windows_layout: cfg!(target_os = "windows") && !fullscreen,
            show_library_actions,
            interaction_blocked,
            favorite_state: favorite_state_for_ui,
            favorite_pending,
            direction_default_label,
            direction_is_default,
            direction_button_label,
            effective_direction,
            opposite_direction,
            opposite_direction_label,
            quality_override,
            external_buttons,
            display_spread_setting: display_spread_setting.clone(),
            spread: spread.to_owned(),
            document_present: self.document.is_some() || retained_book_display,
            spread_selected: self.document.is_some() || retained_book_display,
            cover_blank_active: retained_cover_blank.unwrap_or_else(|| {
                self.document
                    .as_ref()
                    .is_some_and(|document| document.cover_blank)
            }),
            slideshow_active: retained_slideshow_active.unwrap_or_else(|| self.slideshow_active()),
            slideshow_interval_secs: retained_slideshow_interval.unwrap_or_else(|| {
                self.document
                    .as_ref()
                    .map(ViewerDocument::slideshow_interval_secs)
                    .unwrap_or(0.5)
            }),
        }
    }

    pub(super) fn presentation_window_state(&self, window: &Window) -> (bool, f32, f32, bool) {
        let fullscreen = window.is_fullscreen();
        let viewport = window.viewport_size();
        let viewport_height = viewport.height / px(1.);
        let top_hover_end = Self::fullscreen_top_hover_end();
        let pointer_y = window.mouse_position().y / px(1.);
        let pointer_near_overlay = fullscreen
            && pointer_y >= 0.
            && pointer_y < viewport_height
            && (pointer_y <= top_hover_end
                || pointer_y >= viewport_height - VIEWER_FULLSCREEN_BOTTOM_REGION);
        let overlay_visible = !fullscreen
            || pointer_near_overlay
            || self
                .fullscreen_overlay_until
                .is_some_and(|until| Instant::now() <= until)
            || self.progress_dragging;
        (fullscreen, top_hover_end, viewport_height, overlay_visible)
    }

    fn dialogs_input(
        &self,
        display_path: &Path,
        language: UiLanguage,
        window: &Window,
    ) -> ViewerDialogsInput {
        let delete_name = display_path
            .file_stem()
            .or_else(|| self.source.file_name())
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let delete_viewport_height = (window.viewport_size().height / px(1.) - 16.).max(0.);
        ViewerDialogsInput {
            delete_name,
            delete_viewport_height,
            delete_content_max_height: (delete_viewport_height - 160.).max(0.),
            language,
            delete_book_dialog_open: self.delete_book_dialog_open,
            delete_book_choice: self.delete_book_choice,
            page_range_dialog_open: self.page_range_dialog_open,
            page_range_delete_choice: self.page_range_delete_choice,
            delete_start: self.delete_start,
            delete_end: self.delete_end,
            page_range_rebuild_in_flight: self.page_range_rebuild_in_flight,
            page_range_confirm_enabled: self.page_range_confirm_enabled(),
            page_range_delete_error: self.page_range_delete_error.clone(),
        }
    }

    fn help_input(
        &self,
        fullscreen: bool,
        retained_snapshot: Option<&ViewerDisplaySnapshot>,
        retained_book_display: bool,
    ) -> ViewerHelpInput {
        let has_visible_content = retained_snapshot
            .is_some_and(|snapshot| snapshot.pages.iter().any(|page| page.image.is_some()));
        let retained_help = retained_book_display.then_some(retained_snapshot).flatten();
        let can_library = retained_help
            .map(|snapshot| snapshot.library_actions_available)
            .unwrap_or_else(|| self.has_library_capabilities());
        let delete_start = retained_help
            .map(|snapshot| snapshot.delete_start)
            .unwrap_or(self.delete_start);
        let delete_end = retained_help
            .map(|snapshot| snapshot.delete_end)
            .unwrap_or(self.delete_end);
        let boundary_preview_direction = retained_help
            .map(|snapshot| snapshot.help_boundary_preview_direction)
            .unwrap_or_else(|| self.current_boundary_preview_direction());
        let pending_target_has_error = !retained_book_display
            && self.document.as_ref().is_some_and(|document| {
                document
                    .display_pages()
                    .iter()
                    .any(|page| document.errors.contains_key(page))
            });
        ViewerHelpInput {
            visible: self.app_settings.viewer_show_operation_help
                && !fullscreen
                && !self.delete_book_dialog_open
                && !self.page_range_dialog_open
                && (retained_book_display
                    || (!self.pending_placeholder_visible && !pending_target_has_error))
                && has_visible_content,
            can_library,
            delete_start,
            delete_end,
            boundary_preview_direction,
        }
    }
}
