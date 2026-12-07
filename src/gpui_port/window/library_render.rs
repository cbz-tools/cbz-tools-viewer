use super::*;

#[derive(Clone, Copy)]
struct LibraryPaneLayout {
    left_width: f32,
    min_left_width: f32,
    max_left_width: f32,
}

#[derive(Clone)]
pub(super) struct LibraryRenderLabels {
    pub(super) visible: usize,
    language: UiLanguage,
    sort_label: &'static str,
    active_scope_label: Option<String>,
}

#[derive(Clone)]
pub(super) struct LibraryPresentationSnapshot {
    pane_layout: LibraryPaneLayout,
    pub(super) labels: LibraryRenderLabels,
    pub(super) grid_geometry: Option<LibraryGridGeometry>,
    pub(super) grid_rows: usize,
    pub(super) grid_row_sizes: Option<Rc<Vec<gpui_kit::Size<gpui_kit::Pixels>>>>,
    pub(super) grid_scrollbar_visible: bool,
}

impl LibraryWindow {
    pub(super) fn show_library_notification(
        &mut self,
        message: impl Into<gpui_kit::SharedString>,
        timeout: Option<Duration>,
        window: &mut Window,
        cx: &mut App,
    ) {
        // An explicit notification supersedes any status pending its next render.
        self.observed_status.clone_from(&self.status);

        // Dropping the previous task cancels its pending removal of this shared ID.
        self.status_notification_task = None;
        window.push_notification(
            Notification::info(message)
                .id::<LibraryNotification>()
                .autohide(timeout.is_none()),
            cx,
        );
        if let Some(timeout) = timeout {
            let window_handle = self.window_handle;
            self.status_notification_task = Some(cx.spawn(async move |cx: &mut AsyncApp| {
                cx.background_executor().timer(timeout).await;
                let _ = cx.update_window(window_handle, |_, window, cx| {
                    window.remove_notification::<LibraryNotification>(cx);
                });
            }));
        }
    }
}

impl Drop for LibraryWindow {
    fn drop(&mut self) {
        let y = self
            .filter_scroll_restore_y
            .as_ref()
            .filter(|(root, _)| root == &self.model.root)
            .map(|(_, y)| *y)
            .unwrap_or_else(|| -(self.grid_scroll.offset().y / px(1.)));
        if y.is_finite() {
            self.model.session.grid_scroll_y = y.max(0.0);
        }
        self.model.flush();
    }
}

impl Render for LibraryWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_preview_window_lifecycle(window, cx);
        let presentation = self
            .presentation_snapshot
            .as_ref()
            .expect("Library presentation inputs are published before draw")
            .clone();
        let pane_layout = presentation.pane_layout;
        let render_labels = presentation.labels.clone();
        let visible = render_labels.visible;
        let language = render_labels.language;
        let library_key_context = if self.inline_rename.is_some() {
            LIBRARY_INLINE_RENAME_KEY_CONTEXT
        } else {
            LIBRARY_KEY_CONTEXT
        };
        let library_grid_key_context = if self.inline_rename.is_some() {
            LIBRARY_GRID_INLINE_RENAME_KEY_CONTEXT
        } else {
            LIBRARY_GRID_KEY_CONTEXT
        };
        let body = self.render_library_body(window, pane_layout, visible, language, cx);
        let settings_panel = self.settings_panel.clone();
        let divider_reset_tracker = if window.has_active_dialog(cx) {
            None
        } else {
            self.divider_reset_tracker(settings_panel.is_some())
        };
        let toolbar = self
            .toolbar_entity
            .clone()
            .cached(
                gpui_kit::StyleRefinement::default()
                    .w_full()
                    .h(px(LIBRARY_TOOLBAR_HEIGHT)),
            )
            .into_any_element();
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(crate::gpui_port::theme::color(
                cx,
                crate::gpui_port::theme::UiColor::Surface,
            ))
            .text_color(crate::gpui_port::theme::color(
                cx,
                crate::gpui_port::theme::UiColor::Foreground,
            ))
            .key_context(library_key_context)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.cancel_inline_rename(window, cx, false);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, window, cx| {
                    this.cancel_inline_rename(window, cx, false);
                }),
            )
            .on_action(cx.listener(|this, shortcut: &LibraryShortcut, window, cx| {
                this.dispatch_shortcut(shortcut, window, cx);
            }))
            .on_action(
                cx.listener(|_, _: &gpui_kit::base::actions::Cancel, _, cx| cx.stop_propagation()),
            )
            .capture_action(
                cx.listener(|this, _: &gpui_kit::base::input::Escape, window, cx| {
                    // Test composition before the input action can unmark it.
                    let Some(input) = this.inline_rename.as_ref().map(|edit| edit.input.clone())
                    else {
                        return;
                    };
                    if input.read(cx).focus_handle(cx).is_focused(window)
                        && !edit_input_is_composing(&input, window, cx)
                    {
                        this.cancel_inline_rename(window, cx, true);
                        cx.stop_propagation();
                    }
                }),
            )
            .capture_key_up(cx.listener(|this, _: &gpui_kit::KeyUpEvent, window, cx| {
                // The Kit dialog is a sibling of this Library surface.
                if this.confirmation_blocks_library_input() || window.has_active_dialog(cx) {
                    cx.stop_propagation();
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.keyboard(event, window, cx);
            }))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                #[cfg(windows)]
                let own_drag_active = crate::platform::windows_dispatch::external_drag_active();
                #[cfg(not(windows))]
                let own_drag_active = false;
                if !own_drag_active
                    && !this.has_modal_input_blocker()
                    && !window.has_active_dialog(cx)
                {
                    this.handle_external_drop(paths, cx);
                }
            }))
            .child(toolbar)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    .track_focus(&self.focus)
                    .key_context(library_grid_key_context)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            if !this.has_modal_input_blocker() && !window.has_active_dialog(cx) {
                                window.focus(&this.focus, cx);
                            }
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Navigate(NavigationDirection::Back),
                        cx.listener(|this, _, window, cx| {
                            if !this.has_modal_input_blocker() && !window.has_active_dialog(cx) {
                                this.navigate_backward(cx);
                            }
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Navigate(NavigationDirection::Forward),
                        cx.listener(|this, _, window, cx| {
                            if !this.has_modal_input_blocker() && !window.has_active_dialog(cx) {
                                this.navigate_forward(cx);
                            }
                        }),
                    )
                    .child(body)
                    .children(divider_reset_tracker),
            )
            .children(settings_panel)
            .when(
                self.settings_panel.is_some() && self.confirmation_blocks_library_input(),
                |surface| {
                    surface.child(crate::gpui_port::components::modal_input_barrier(
                        div().absolute().inset_0(),
                    ))
                },
            )
    }
}

impl LibraryWindow {
    pub(super) fn publish_library_presentation_inputs(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let (Some(settings), Some(panel)) = (
            self.pending_settings_panel_reload.take(),
            self.settings_panel.clone(),
        ) {
            let settings = panel.update(cx, |panel, cx| {
                panel.apply_external_settings(settings, window, cx)
            });
            self.install_app_settings(settings, cx);
        }
        if self.inline_rename.is_some() && !self.inline_rename_is_current() {
            self.cancel_inline_rename(window, cx, true);
        }

        let mut resized_preview_pointer = None;
        let ctrl_wheel_delta = std::mem::take(&mut self.ctrl_wheel_delta);
        if ctrl_wheel_delta != 0 {
            let changed = self.set_thumb_size_delta(ctrl_wheel_delta, cx);
            if changed {
                resized_preview_pointer = self.ctrl_wheel_pointer.take().or_else(|| {
                    self.preview
                        .pointer_context
                        .as_ref()
                        .map(|context| (context.screen_x, context.screen_y))
                });
                if resized_preview_pointer.is_none() && self.preview.target.is_some() {
                    self.stop_preview(cx);
                }
            }
        }
        self.ctrl_wheel_pointer = None;

        #[cfg(target_os = "windows")]
        crate::platform::windows_window::install_caption_keyboard_menu_handler(
            window,
            !self.has_modal_input_blocker(),
        );
        #[cfg(windows)]
        crate::platform::windows_window::sync_native_titlebar_theme(
            window,
            crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::Surface),
            crate::gpui_port::theme::color(cx, crate::gpui_port::theme::UiColor::SurfaceForeground),
            &mut self.native_titlebar_colors,
        );

        self.reconcile_preview_for_presentation(cx);
        self.prepare_window_geometry(window, cx);
        self.publish_library_tree_input(cx);
        self.sync_presentation_inputs(window, cx);
        // Recalculate the virtual-grid column count from the current window and pane
        // geometry before draw. The measured virtual-list viewport remains an explicit
        // post-layout input from its layout callback.
        let pane_layout = self.prepare_grid_layout(window, cx, resized_preview_pointer);
        self.publish_history_presentation_input(pane_layout.left_width, cx);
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
        let visible = self.model.visible_count();
        if visible == 0 {
            self.clear_visible_artifact_ids();
            self.replace_visible_display_tasks(Vec::new());
            if self.preview.target.is_some() {
                self.stop_preview(cx);
            }
        }
        let filter_input = self.library_filter_input(
            self.model.session.left_pane_visible
                && self.model.session.left_pane_tab == LeftPaneTab::Filter,
        );
        self.filter_entity
            .update(cx, |filter, cx| filter.update_input(filter_input, cx));
        let toolbar_input = self.library_toolbar_input(window, cx);
        self.toolbar_entity
            .update(cx, |toolbar, cx| toolbar.update_input(toolbar_input, cx));
        self.publish_tabs_input(cx);

        let status_message = self.status.clone();
        if self.observed_status != status_message {
            self.observed_status.clone_from(&status_message);
            let is_internal_status = status_message.is_empty()
                || status_message.starts_with("Scanning ")
                || status_message.ends_with(" entries");
            if !is_internal_status {
                self.show_library_notification(
                    status_message,
                    Some(Duration::from_secs(2)),
                    window,
                    cx,
                );
            }
        }

        let labels = self.prepare_presentation_labels();
        let visible_items = self.model.visible_count();
        let (grid_rows, grid_row_sizes) = if self.app_settings.library_view_mode
            == LibraryViewMode::Details
        {
            let rows = visible_items;
            let key = (
                self.model.visible_revision(),
                rows,
                LIBRARY_DETAILS_ROW_HEIGHT.to_bits(),
            );
            let row_sizes = match self.grid_row_sizes.as_ref() {
                Some((cached_key, sizes)) if *cached_key == key => Rc::clone(sizes),
                _ => {
                    let sizes = Rc::new(
                        (0..rows)
                            .map(|row| {
                                let height = if row.saturating_add(1) < rows {
                                    LIBRARY_DETAILS_ROW_HEIGHT
                                } else {
                                    LIBRARY_DETAILS_ROW_HEIGHT - LIBRARY_GRID_ROW_SPACING
                                };
                                size(px(1.), px(height))
                            })
                            .collect(),
                    );
                    self.grid_row_sizes = Some((key, Rc::clone(&sizes)));
                    sizes
                }
            };
            (rows, Some(row_sizes))
        } else {
            self.grid_geometry.map_or((0, None), |geometry| {
                let rows = geometry.row_count(visible_items);
                let key = (
                    self.model.visible_revision(),
                    rows,
                    geometry.thumb_height.to_bits(),
                );
                let row_sizes = match self.grid_row_sizes.as_ref() {
                    Some((cached_key, sizes)) if *cached_key == key => Rc::clone(sizes),
                    _ => {
                        let sizes = Rc::new(
                            (0..rows)
                                .map(|row| size(px(1.), px(geometry.row_element_height(row, rows))))
                                .collect(),
                        );
                        self.grid_row_sizes = Some((key, Rc::clone(&sizes)));
                        sizes
                    }
                };
                (rows, Some(row_sizes))
            })
        };
        self.presentation_snapshot = Some(LibraryPresentationSnapshot {
            pane_layout,
            labels,
            grid_geometry: self.grid_geometry,
            grid_rows,
            grid_row_sizes,
            grid_scrollbar_visible: self.grid_scrollbar_visible,
        });
        let grid_input = self.library_grid_input();
        self.grid_entity
            .update(cx, |grid, cx| grid.update_input(grid_input, cx));
        if self.flush_pending_thumbnail_image_drops(window) {
            self.schedule_thumbnail_drop_retry(cx);
        }
    }

    pub(super) fn publish_tabs_input(&mut self, cx: &mut App) {
        let input = LibraryTabsInput {
            selected: self.model.session.left_pane_tab,
            language: self.app_settings.ui_language,
            displayed: self.model.session.left_pane_visible,
        };
        self.tabs
            .update(cx, |tabs, cx| tabs.update_input(input, cx));
    }

    fn publish_library_tree_input(&mut self, cx: &mut Context<Self>) {
        let revision = self.tree.view_revision();
        if revision != self.tree_rows_snapshot_revision {
            self.tree_rows_snapshot = Arc::new(self.tree.rows());
            self.tree_rows_snapshot_revision = revision;
        }
        if let Some(index) = self
            .tree
            .take_scroll_to_active_row(&self.tree_rows_snapshot, &self.model.root)
        {
            self.tree_scroll
                .scroll_to_item(index, gpui_kit::ScrollStrategy::Nearest);
        }
        let input = library_tree::LibraryTreeInput {
            revision,
            root: self.model.root.clone(),
            favorite_dirs: self
                .model
                .session
                .favorite_dirs
                .iter()
                .map(PathBuf::from)
                .collect(),
            rows: Arc::clone(&self.tree_rows_snapshot),
            language: self.app_settings.ui_language,
            displayed: self.model.session.left_pane_visible
                && self.model.session.left_pane_tab == LeftPaneTab::Library,
        };
        self.tree_entity
            .update(cx, |tree, cx| tree.update_input(input, cx));
    }

    fn sync_presentation_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.clear_path_input_pending {
            self.directory_input.update(cx, |state, cx| {
                state.set_value(String::new(), window, cx);
            });
            self.clear_path_input_pending = false;
        }
        let current_directory = self.model.root.to_string_lossy().into_owned();
        if self.last_synced_directory != current_directory {
            self.directory_input.update(cx, |state, cx| {
                state.set_value(current_directory.clone(), window, cx);
            });
            self.last_synced_directory.clone_from(&current_directory);
        }
        if let Some(keyword) = self.pending_search_input_value.take() {
            self.search.update(cx, |state, cx| {
                state.set_value(keyword, window, cx);
            });
        }
        let search_hint = self
            .model
            .root
            .file_name()
            .map(|name| {
                format!(
                    "{}{}",
                    name.to_string_lossy(),
                    tr(self.app_settings.ui_language, TextKey::SearchInFolder)
                )
            })
            .unwrap_or_else(|| tr(self.app_settings.ui_language, TextKey::SearchAll).to_owned());
        if self.search_placeholder != search_hint {
            self.search.update(cx, |state, cx| {
                state.set_placeholder(search_hint.clone(), window, cx);
            });
            self.search_placeholder = search_hint;
        }
    }

    fn prepare_grid_layout(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        resized_preview_pointer: Option<(f32, f32)>,
    ) -> LibraryPaneLayout {
        let viewport_width = window.viewport_size().width / px(1.);
        let min_left_width = LIBRARY_LEFT_PANE_MIN_WIDTH.min(viewport_width);
        let max_left_width = (viewport_width - LIBRARY_GRID_MIN_WIDTH)
            .max(min_left_width)
            .min(viewport_width);
        let restored_left_width = self
            .model
            .session
            .left_pane_width
            .filter(|width| width.is_finite() && *width >= LIBRARY_LEFT_PANE_MIN_WIDTH)
            .unwrap_or(LIBRARY_LEFT_PANE_DEFAULT_WIDTH)
            .clamp(min_left_width, max_left_width);
        let left_width = self
            .left_pane_resize
            .read(cx)
            .sizes()
            .first()
            .map(|width| *width / px(1.))
            .filter(|width| {
                width.is_finite() && *width >= min_left_width && *width <= max_left_width
            })
            .unwrap_or(restored_left_width);
        let available_width = if self.model.session.left_pane_visible {
            (viewport_width - left_width - 16.).max(0.)
        } else {
            (viewport_width - 16.).max(0.)
        };
        let item_count = self.model.visible_count();
        let grid_layout = LibraryGridLayout::new(
            available_width,
            self.app_settings.clamped_display_w() as f32,
            self.app_settings.thumb_w(),
            self.app_settings.thumb_h(),
            item_count,
            self.grid_viewport_height,
        );
        self.grid_scrollbar_visible =
            if self.app_settings.library_view_mode == LibraryViewMode::Details {
                self.grid_viewport_height.is_some_and(|height| {
                    library_details_geometry(available_width).content_height(item_count) > height
                })
            } else {
                grid_layout.scrollbar_visible
            };
        self.columns = grid_layout.geometry.columns;
        self.grid_geometry = Some(grid_layout.geometry);
        self.schedule_visible_artifact_reconcile(cx);
        if let Some((x, y)) = resized_preview_pointer {
            self.refresh_hover_preview_after_scan(x, y, cx);
        }
        if std::mem::take(&mut self.scroll_primary_into_view_pending) {
            let primary = self.model.primary.clone();
            let selected_at = primary
                .as_ref()
                .and_then(|primary| self.model.visible_index_for_selection(primary));
            if let Some(at) = selected_at
                && self.scroll_visible_index_into_view(at, window)
                && let Some((x, y)) = self
                    .preview
                    .pointer_context
                    .as_ref()
                    .map(|context| (context.screen_x, context.screen_y))
            {
                self.refresh_hover_preview_after_scan(x, y, cx);
            }
        }
        if let Some(path) = self.pending_navigation_selection.take()
            && let Some(at) = self.model.visible.iter().position(|index| {
                self.model.entries.get(*index).is_some_and(|entry| {
                    crate::util::path_eq::paths_equivalent_for_selection(entry.path(), &path)
                })
            })
        {
            self.select_at_and_reveal(at, false, window, cx);
        }
        LibraryPaneLayout {
            left_width,
            min_left_width,
            max_left_width,
        }
    }

    fn prepare_presentation_labels(&self) -> LibraryRenderLabels {
        let visible = self.model.visible_count();
        let language = self.app_settings.ui_language;
        let sort_label = match &self.model.sort_key {
            crate::domain::sort::SortKey::NameNatural => tr(language, TextKey::SortByName),
            crate::domain::sort::SortKey::Modified => tr(language, TextKey::SortByModified),
            crate::domain::sort::SortKey::Extension => tr(language, TextKey::SortByExtension),
            crate::domain::sort::SortKey::Size => tr(language, TextKey::SortBySize),
            crate::domain::sort::SortKey::PageCount => tr(language, TextKey::SortByPageCount),
        };
        let active_scope_label = match &self.model.scope {
            LibraryScope::Any => None,
            LibraryScope::Favorites => Some(tr(language, TextKey::FavoritesScopeLabel).to_owned()),
            LibraryScope::Unread => Some(tr(language, TextKey::Unread).to_owned()),
            LibraryScope::Reading => Some(tr(language, TextKey::Reading).to_owned()),
            LibraryScope::Read => Some(tr(language, TextKey::Read).to_owned()),
            LibraryScope::Extension(extension) => Some(extension.to_ascii_uppercase()),
            LibraryScope::Uncategorized => Some(tr(language, TextKey::Uncategorized).to_owned()),
            LibraryScope::NamedGroup(name) => Some(name.clone()),
        };
        LibraryRenderLabels {
            visible,
            language,
            sort_label,
            active_scope_label,
        }
    }

    fn render_library_body(
        &mut self,
        window: &mut Window,
        pane_layout: LibraryPaneLayout,
        visible: usize,
        language: UiLanguage,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let contents = if visible == 0 {
            let message = if self.model.is_scanning {
                tr(language, TextKey::Loading)
            } else if self.model.root.as_os_str().is_empty() {
                tr(language, TextKey::LibraryEmpty)
            } else {
                tr(language, TextKey::NoMatchingBooks)
            };
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(16.))
                .text_color(crate::gpui_port::theme::color(
                    cx,
                    crate::gpui_port::theme::UiColor::MutedForeground,
                ))
                .child(message)
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(0.))
                .child(self.grid_entity.clone())
                .into_any_element()
        };
        let left_pane = self
            .model
            .session
            .left_pane_visible
            .then(|| self.left_pane(window, pane_layout.left_width, cx));
        let central_content = div()
            .size_full()
            .min_w(px(0.))
            .min_h(px(0.))
            .flex()
            .flex_col()
            .p(px(8.))
            .bg(crate::gpui_port::theme::color(
                cx,
                crate::gpui_port::theme::UiColor::Background,
            ))
            .child(contents)
            .into_any_element();
        if let Some(pane) = left_pane {
            h_resizable("library-content-split")
                .with_state(&self.left_pane_resize)
                .child(
                    resizable_panel()
                        .size(px(pane_layout.left_width))
                        .size_range(px(pane_layout.min_left_width)..px(pane_layout.max_left_width))
                        .fixed()
                        .child(pane),
                )
                .child(resizable_panel().child(central_content))
                .into_any_element()
        } else {
            central_content
        }
    }

    fn divider_reset_tracker(&self, settings_panel_open: bool) -> Option<AnyElement> {
        (self.model.session.left_pane_visible
            && !self.confirmation_blocks_library_input()
            && !settings_panel_open)
            .then(|| {
                pane_divider_gesture_capture(
                    self.left_pane_resize.clone(),
                    self.divider_click_start.clone(),
                )
            })
    }

    fn reconcile_preview_for_presentation(&mut self, cx: &mut Context<Self>) {
        let preview_invalidated = self
            .preview
            .target
            .as_ref()
            .or(self.preview.hovered.as_ref())
            .and_then(|id| {
                let current_scroll_y = (-(self.grid_scroll.offset().y / px(1.))).max(0.0);
                let scroll_changed = self.preview.scroll_y.is_some_and(|preview_scroll_y| {
                    (preview_scroll_y - current_scroll_y).abs() > 0.5
                });
                let source_matches = self.preview.target.as_ref() != Some(id)
                    || self.model.source_snapshots.get(id).is_some_and(|snapshot| {
                        self.source_matches_revision(
                            id,
                            snapshot.path.as_ref(),
                            snapshot.size,
                            snapshot.modified,
                        )
                    });
                (scroll_changed || !source_matches)
                    .then(|| (id.clone(), scroll_changed, source_matches))
            });
        if let Some((id, scroll_changed, source_matches)) = preview_invalidated {
            if !source_matches {
                let pointer_context = self.preview.pointer_context.clone();
                let current_scroll_y = (-(self.grid_scroll.offset().y / px(1.))).max(0.0);
                self.stop_preview(cx);
                self.preview
                    .enter_hover(id, current_scroll_y, pointer_context);
            } else if scroll_changed {
                let pointer_position = self
                    .preview
                    .pointer_context
                    .as_ref()
                    .map(|context| (context.screen_x, context.screen_y));
                if let Some((x, y)) = pointer_position {
                    self.refresh_hover_preview_at_pointer(x, y, cx);
                } else {
                    self.stop_preview(cx);
                }
            }
        }
    }

    fn prepare_window_geometry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.model.root.clone();
        if let Some(path) = self.tree.prepare(Some(&root)) {
            self.navigate_directory(path, cx);
        }
        let bounds = window.bounds();
        let bounds_snapshot = [
            bounds.origin.x / px(1.),
            bounds.origin.y / px(1.),
            bounds.size.width / px(1.),
            bounds.size.height / px(1.),
        ];
        let mut persist_window_geometry = true;
        #[cfg(windows)]
        if let Some(target_rect) = self.startup_outer_rect {
            if window.is_maximized() || window.is_fullscreen() {
                persist_window_geometry = false;
            } else {
                self.startup_outer_rect_adjustment_attempts = self
                    .startup_outer_rect_adjustment_attempts
                    .saturating_add(1);
                match crate::platform::windows_window::set_outer_window_rect(window, target_rect) {
                    crate::platform::windows_window::StartupRestoreRectAdjustment::Applied => {
                        self.startup_outer_rect = None;
                        self.startup_outer_rect_restore_failed = false;
                        self.startup_outer_rect_failure_bounds = None;
                    }
                    crate::platform::windows_window::StartupRestoreRectAdjustment::Retry => {
                        persist_window_geometry = false;
                        if self.startup_outer_rect_adjustment_attempts >= 10 {
                            self.startup_outer_rect = None;
                            self.startup_outer_rect_restore_failed = true;
                            self.startup_outer_rect_failure_bounds = Some(bounds_snapshot);
                        } else {
                            self.schedule_startup_outer_rect_retry(cx);
                        }
                    }
                }
            }
        }
        #[cfg(windows)]
        if self.startup_outer_rect_restore_failed {
            let user_changed_bounds =
                self.startup_outer_rect_failure_bounds
                    .is_some_and(|previous| {
                        previous
                            .iter()
                            .zip(bounds_snapshot)
                            .any(|(previous, current)| (previous - current).abs() > 0.5)
                    });
            if user_changed_bounds && !window.is_maximized() && !window.is_fullscreen() {
                self.startup_outer_rect_restore_failed = false;
                self.startup_outer_rect_failure_bounds = None;
            } else {
                persist_window_geometry = false;
            }
        }
        #[cfg(windows)]
        let native_outer_rect = crate::platform::windows_window::outer_window_rect(window);
        #[cfg(not(windows))]
        let native_outer_rect = None;
        #[cfg(windows)]
        if native_outer_rect.is_none() {
            persist_window_geometry = false;
        }
        let outer_rect = native_outer_rect.unwrap_or([
            bounds.origin.x / px(1.),
            bounds.origin.y / px(1.),
            bounds.size.width / px(1.),
            bounds.size.height / px(1.),
        ]);
        let position = [outer_rect[0], outer_rect[1]];
        let bounds_size = [outer_rect[2], outer_rect[3]];
        let monitor_rect = window.display(cx).map(|display| {
            let bounds = display.bounds();
            [
                bounds.origin.x / px(1.),
                bounds.origin.y / px(1.),
                bounds.size.width / px(1.),
                bounds.size.height / px(1.),
            ]
        });
        let full_size = monitor_rect
            .map(|rect| [rect[2], rect[3]])
            .unwrap_or(bounds_size);
        self.viewer_launch_geometry = ViewerLaunchGeometry {
            window_pos: Some(position),
            monitor_rect,
            fullscreen_target: Some([position[0], position[1], full_size[0], full_size[1]]),
        };
        if persist_window_geometry && !window.is_maximized() {
            self.model.session.window_x = Some(outer_rect[0]);
            self.model.session.window_y = Some(outer_rect[1]);
            self.model.session.window_w = outer_rect[2];
            self.model.session.window_h = outer_rect[3];
        }
    }
}
