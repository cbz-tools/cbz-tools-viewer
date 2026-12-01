use super::*;

pub(super) struct LibraryInitialState {
    pub(super) model: LibraryModel,
    resources: PerformanceResources,
    app_settings: AppSettings,
    settings_revision: Option<(std::time::SystemTime, u64)>,
}

impl LibraryInitialState {
    pub(super) fn load(initial_library_dir: Option<PathBuf>) -> Self {
        let mut model = LibraryModel::restore();
        if let Some(path) = initial_library_dir {
            model.root = crate::infra::fs::normalize_dir_path(path);
        }
        // DXGI adapter discovery can pump native messages. Do it before GPUI
        // opens a window and takes the launch App borrow.
        let resources = detect_pc_resources();
        let app_settings = AppSettings::load_with_resources(&resources);
        Self {
            model,
            resources,
            app_settings,
            settings_revision: AppSettings::settings_file_revision(),
        }
    }
}

impl LibraryWindow {
    pub(super) fn has_modal_input_blocker(&self) -> bool {
        modal_input_blocked(
            self.pending_confirmation.is_some(),
            self.settings_panel.is_some(),
            self.rename_dialog.is_some(),
            self.properties_dialog.is_some(),
            self.group_dialog.is_some(),
            self.about_dialog_open,
        )
    }

    pub(super) fn schedule_startup_outer_rect_retry(&mut self, cx: &mut Context<Self>) {
        if self.startup_outer_rect_retry_scheduled {
            return;
        }
        self.startup_outer_rect_retry_scheduled = true;
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx: &mut AsyncApp| {
            cx.background_executor()
                .timer(Duration::from_millis(16))
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.startup_outer_rect_retry_scheduled = false;
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn new(
        window: &mut Window,
        initial: LibraryInitialState,
        cx: &mut Context<Self>,
    ) -> Self {
        let LibraryInitialState {
            model,
            resources,
            app_settings,
            settings_revision,
        } = initial;
        let startup_outer_rect =
            (cfg!(windows) && model.session.window_x.is_some() && model.session.window_y.is_some())
                .then(|| model.session.valid_window_geometry());
        let grid_scroll = VirtualListScrollHandle::new();
        let left_pane_scroll = VirtualListScrollHandle::new();
        let history_scroll = VirtualListScrollHandle::new();
        let tree_scroll = VirtualListScrollHandle::new();
        if model.session.grid_scroll_y.is_finite() && model.session.grid_scroll_y > 0.0 {
            grid_scroll.set_offset(point(px(0.), px(-model.session.grid_scroll_y)));
        }
        let search_hint = model
            .root
            .file_name()
            .map(|name| {
                format!(
                    "{}{}",
                    name.to_string_lossy(),
                    tr(app_settings.ui_language, TextKey::SearchInFolder)
                )
            })
            .unwrap_or_else(|| tr(app_settings.ui_language, TextKey::SearchAll).to_owned());
        let search = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(search_hint.clone())
                .default_value(model.keyword.clone())
        });
        let initial_directory = model.root.to_string_lossy().into_owned();
        let directory_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(tr(app_settings.ui_language, TextKey::EnterPathHint))
                .default_value(initial_directory.clone())
        });
        let _directory_subscription = cx.subscribe_in(
            &directory_input,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } if this.path_editing => {
                    this.navigate_to_directory_input(window, cx);
                }
                InputEvent::Blur if this.path_editing => {
                    this.cancel_path_edit_after_blur(window, cx);
                }
                InputEvent::Focus | InputEvent::Blur => {
                    cx.notify();
                }
                _ => {}
            },
        );
        let _search_subscription = cx.subscribe_in(&search, window, {
            let search = search.clone();
            move |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    let value = search.read(cx).value().to_string();
                    this.apply_library_filter(value, false, cx);
                } else if matches!(event, InputEvent::Focus | InputEvent::Blur) {
                    cx.notify();
                }
            }
        });
        let artifact_gate = Arc::new(RwLock::new(()));
        let thumb_disk_cache = crate::infra::cache::open_thumb_cache().map(Arc::new);
        let artifact_failure_cache =
            ArtifactFailureDiskCache::open(ArtifactFailureDiskCache::default_root()).ok();
        let (tx, rx) = mpsc::channel();
        let worker = Arc::new(ThumbWorker::spawn(
            RepaintNotifier::new(move || {
                let _ = tx.send(());
            }),
            artifact_gate.clone(),
        ));
        let (external_tx, external_rx) = mpsc::channel();
        let external_worker =
            Arc::new(ExternalToolWorker::spawn(RepaintNotifier::new(move || {
                let _ = external_tx.send(());
            })));
        let (tree_wake_tx, tree_wake_rx) = mpsc::channel();
        let mut tree = FolderTreeState::default();
        tree.set_wake_sender(tree_wake_tx);
        let tree_rows_snapshot = Arc::new(tree.rows());
        let tree_rows_snapshot_revision = tree.view_revision();
        let tree_input = library_tree::LibraryTreeInput {
            revision: tree_rows_snapshot_revision,
            root: model.root.clone(),
            favorite_dirs: model
                .session
                .favorite_dirs
                .iter()
                .map(PathBuf::from)
                .collect(),
            rows: Arc::clone(&tree_rows_snapshot),
            language: app_settings.ui_language,
            displayed: model.session.left_pane_visible
                && model.session.left_pane_tab == LeftPaneTab::Library,
        };
        let tree_entity =
            cx.new(|_| library_tree::LibraryTree::new(tree_input, tree_scroll.clone()));
        let filter_input = library_filter::library_filter_input_from_model(
            &model,
            app_settings.ui_language,
            model.session.left_pane_visible && model.session.left_pane_tab == LeftPaneTab::Filter,
        );
        let filter_entity = cx.new(|_| library_filter::LibraryFilter::new(filter_input));
        let history_input = library_history_entity::LibraryHistoryInput {
            view: model.session.history_view,
            items: Rc::new(Vec::new()),
            row_sizes: Rc::new(Vec::new()),
            images: HashMap::new(),
            language: app_settings.ui_language,
            displayed: model.session.left_pane_visible
                && model.session.left_pane_tab == LeftPaneTab::History,
            pane_width_bits: 0.0_f32.to_bits(),
            hud_font_size_bits: app_settings.library_hud_font_size().to_bits(),
            hud_style: app_settings.library_hud_style,
            theme_revision: 0,
            image_revision: 0,
            viewport_height_bits: 0.0_f32.to_bits(),
        };
        let history_entity = cx.new(|_| {
            library_history_entity::LibraryHistory::new(history_input, history_scroll.clone())
        });
        let (directory_watch_tx, directory_watch_rx) = mpsc::channel();
        let directory_watcher = LibraryChangeWatcher::new(RepaintNotifier::new(move || {
            let _ = directory_watch_tx.send(());
        }));
        directory_watcher.set_path(Some(model.root.as_path()));
        let focus = cx.focus_handle();
        let settings_menu_focus = cx.focus_handle();
        let toolbar_input = library_toolbar::library_toolbar_input_for_state(
            &model,
            &app_settings,
            false,
            false,
            false,
            (None, None, false),
        );
        let toolbar = cx.new(|_| {
            library_toolbar::LibraryToolbar::new(
                toolbar_input,
                search.clone(),
                directory_input.clone(),
                settings_menu_focus,
            )
        });
        let confirmation_focus_scope = cx.focus_handle();
        let confirmation_action_focus = cx.focus_handle();
        let confirmation_cancel_focus = cx.focus_handle();
        let confirmation_close_focus = cx.focus_handle();
        let about_focus_scope = cx.focus_handle();
        let about_title_close_focus = cx.focus_handle();
        let about_github_focus = cx.focus_handle();
        let about_latest_focus = cx.focus_handle();
        let about_close_focus = cx.focus_handle();
        let viewport = window.viewport_size();
        let dialogs = cx.new(|_| {
            library_dialogs::LibraryDialogs::new(
                library_dialogs::LibraryDialogsInput {
                    language: app_settings.ui_language,
                    confirmation: None,
                    about_open: false,
                    viewport_width: viewport.width / px(1.),
                    viewport_height: viewport.height / px(1.),
                },
                library_dialogs::LibraryDialogsFocus {
                    confirmation_focus_scope: confirmation_focus_scope.clone(),
                    confirmation_action_focus: confirmation_action_focus.clone(),
                    confirmation_cancel_focus: confirmation_cancel_focus.clone(),
                    confirmation_close_focus: confirmation_close_focus.clone(),
                    about_focus_scope: about_focus_scope.clone(),
                    about_title_close_focus: about_title_close_focus.clone(),
                    about_github_focus: about_github_focus.clone(),
                    about_latest_focus: about_latest_focus.clone(),
                    about_close_focus: about_close_focus.clone(),
                },
            )
        });
        let left_pane_resize = cx.new(|_| ResizableState::default());
        let divider_click_start = Rc::new(Cell::new(None));
        let _left_pane_subscription = cx.subscribe(
            &left_pane_resize,
            |this, state, event: &ResizablePanelEvent, cx| {
                if matches!(event, ResizablePanelEvent::Resized)
                    && let Some(width) = state.read(cx).sizes().first()
                {
                    let width = *width / px(1.);
                    if width.is_finite() {
                        this.model.session.left_pane_width = Some(width);
                        this.model.session.save_library_fields();
                        cx.notify();
                    }
                }
            },
        );
        let library_weak = cx.entity().downgrade();
        let grid_input = library_grid_entity::LibraryGrid::empty_input(&app_settings);
        let grid_entity = cx.new(|_| {
            library_grid_entity::LibraryGrid::new(
                grid_input,
                grid_scroll.clone(),
                library_weak.clone(),
            )
        });
        let tabs_input = LibraryTabsInput {
            selected: model.session.left_pane_tab,
            language: app_settings.ui_language,
            displayed: model.session.left_pane_visible,
        };
        let tabs = cx.new(|_| LibraryTabs {
            library: library_weak,
            input: tabs_input,
        });
        let (ipc_tx, ipc_rx) = mpsc::channel();
        let mut this = Self {
            #[cfg(windows)]
            native_titlebar_colors: None,
            window_handle: window.window_handle(),
            startup_outer_rect,
            startup_outer_rect_adjustment_attempts: 0,
            startup_outer_rect_retry_scheduled: false,
            startup_outer_rect_restore_failed: false,
            startup_outer_rect_failure_bounds: None,
            model,
            tree,
            tree_entity,
            tree_entity_subscription: None,
            history_entity,
            history_entity_subscription: None,
            history_entity_notify_observer: None,
            tree_rows_snapshot,
            tree_rows_snapshot_revision,
            grid_entity,
            grid_entity_subscription: None,
            grid_input_signature: None,
            grid_input_snapshot: None,
            filter_entity,
            filter_entity_subscription: None,
            toolbar_entity: toolbar,
            toolbar_entity_subscription: None,
            directory_watcher,
            ipc_tx,
            app_settings,
            viewer_launch_geometry: ViewerLaunchGeometry::default(),
            resources,
            search,
            pending_search_input_value: None,
            search_placeholder: search_hint,
            directory_input,
            last_synced_directory: initial_directory,
            clear_path_input_pending: false,
            path_editing: false,
            pending_scan_restore: None,
            pending_drop_select: None,
            pending_manual_reload_restore: None,
            pending_navigation_selection: None,
            pending_path_input_selection: None,
            _search_subscription,
            _directory_subscription,
            _left_pane_subscription,
            presentation_update_subscription: None,
            presentation_bounds_subscription: None,
            presentation_snapshot: None,
            left_pane_resize,
            tabs,
            dialogs,
            dialogs_subscription: None,
            divider_click_start,
            focus,
            confirmation_focus_scope,
            confirmation_action_focus,
            confirmation_cancel_focus,
            confirmation_close_focus,
            about_dialog_open: false,
            about_focus_scope,
            about_title_close_focus,
            about_github_focus,
            about_latest_focus,
            about_close_focus,
            thumbnail_store: LibraryThumbnailStore::default(),
            added_history_store: AddedHistoryStore::load(),
            added_history_entries: Vec::new(),
            added_history_revision: 0,
            loaded_added_history_revision: None,
            added_history_save_running: false,
            added_history_save_failed: false,
            added_history_failed_stamp: None,
            close_after_added_history_save: false,
            history_list_cache: None,
            history_reconcile_scheduled: false,
            history_reconcile_generation: 0,
            history_cache_revision: 0,
            history_viewport_height: None,
            history_theme_revision: 0,
            history_demand_key: None,
            history_work_path_index: HashMap::new(),
            history_work_path_revision: None,
            selected_archive_paths_cache: None,
            preview: LibraryPreviewMachine::default(),
            thumb_worker: worker,
            thumb_disk_cache,
            external_worker,
            artifact_gate,
            artifact_failure_cache,
            page_map_failure_cache: HashMap::new(),
            page_map_failure_revision: 0,
            external_tool_running: None,
            external_tool_feedback: None,
            external_tool_config_epoch: 0,
            external_request_id: 1,
            filename_token_selection: HashMap::new(),
            settings_revision,
            scan_generation: 0,
            async_load_generation: 0,
            diff_scan_generation: 0,
            async_load_running: false,
            diff_scan_running: false,
            pending_source_changed_refresh: None,
            kind_config_last_modified: crate::infra::kind_group_store::last_modified(),
            async_external_action_generation: 0,
            status: String::new(),
            observed_status: String::new(),
            status_notification_task: None,
            pending_confirmation: None,
            confirmation_choice: LibraryConfirmationChoice::Confirm,
            confirmation_keys: Default::default(),
            _window_activation: cx.observe_window_activation(window, |this, window, cx| {
                if !window.is_window_active() {
                    this.confirmation_keys = Default::default();
                    this.suspend_preview_for_window(cx);
                }
            }),
            _window_visibility: cx.observe_window_visibility(window, |this, _, window, cx| {
                if !window.is_visible() {
                    this.suspend_preview_for_window(cx);
                }
            }),
            settings_panel: None,
            pending_settings_panel_reload: None,
            rename_dialog: None,
            properties_dialog: None,
            group_dialog: None,
            columns: 4,
            grid_available_width: 0.0,
            grid_scrollbar_visible: false,
            grid_viewport_height: None,
            grid_geometry: None,
            scroll_primary_into_view_pending: false,
            ctrl_wheel_delta: 0,
            ctrl_wheel_pointer: None,
            grid_scroll,
            grid_row_sizes: None,
            filter_scroll_restore_y: None,
            visible_artifact_reconcile_scheduled: false,
            visible_artifact_reconcile_generation: 0,
            visible_artifact_demand_key: None,
            left_pane_scroll,
            history_scroll,
            tree_scroll,
            history_back: Vec::new(),
            history_forward: Vec::new(),
        };
        let library_entity = cx.entity();
        this.presentation_update_subscription =
            Some(
                cx.observe_in(&library_entity, window, |this, _, window, cx| {
                    this.publish_library_presentation_inputs(window, cx);
                }),
            );
        let grid_entity = this.grid_entity.clone();
        this.grid_entity_subscription = Some(cx.subscribe_in(
            &grid_entity,
            window,
            |this, _, event: &library_grid_entity::LibraryGridEvent, _, cx| {
                match event {
                    library_grid_entity::LibraryGridEvent::Select {
                        id,
                        visible_revision,
                        extend,
                        toggle,
                        ..
                    } => {
                        if let Some(at) = this.visible_grid_index_for_id(id, *visible_revision) {
                            this.select_at(at, *extend, *toggle);
                            cx.notify();
                        }
                    }
                    library_grid_entity::LibraryGridEvent::Open {
                        id,
                        visible_revision,
                    } => {
                        if this
                            .visible_grid_index_for_id(id, *visible_revision)
                            .is_some()
                        {
                            this.start_book_by_id(id, cx);
                            cx.notify();
                        }
                    }
                    library_grid_entity::LibraryGridEvent::Hover {
                        id,
                        visible_revision,
                        hovered,
                        delayed,
                    } => {
                        if this
                            .visible_grid_index_for_id(id, *visible_revision)
                            .is_some()
                        {
                            this.handle_grid_hover(id, *hovered, *delayed, cx);
                        }
                    }
                    library_grid_entity::LibraryGridEvent::PointerMove {
                        id,
                        visible_revision,
                        x,
                        y,
                        ..
                    } => {
                        if let Some(at) = this.visible_grid_index_for_id(id, *visible_revision) {
                            this.preview_pointer_move(at, *x, *y, cx);
                        }
                    }
                }
            },
        ));
        let dialogs_entity = this.dialogs.clone();
        this.dialogs_subscription = Some(cx.subscribe_in(
            &dialogs_entity,
            window,
            |this, _, event: &library_dialogs::LibraryDialogsEvent, window, cx| match event {
                library_dialogs::LibraryDialogsEvent::Confirm => {
                    this.confirm_pending_action(window, cx)
                }
                library_dialogs::LibraryDialogsEvent::DiscardAddedHistory => {
                    this.discard_added_history_and_close(window, cx)
                }
                library_dialogs::LibraryDialogsEvent::CancelConfirmation => {
                    this.cancel_pending_confirmation(window, cx)
                }
                library_dialogs::LibraryDialogsEvent::CloseAbout => this.close_about(window, cx),
            },
        ));
        let tree_entity = this.tree_entity.clone();
        this.tree_entity_subscription = Some(cx.subscribe_in(
            &tree_entity,
            window,
            |this, _, event: &library_tree::LibraryTreeEvent, _, cx| match event {
                library_tree::LibraryTreeEvent::AddFavoriteDirectory => {
                    let path = this.model.root.clone();
                    this.model.pin_directory(&path);
                    cx.notify();
                }
                library_tree::LibraryTreeEvent::Toggle(path) => {
                    this.tree.toggle(path);
                    cx.notify();
                }
                library_tree::LibraryTreeEvent::CancelPendingNavigation => {
                    this.tree.cancel_pending_navigation();
                    cx.notify();
                }
                library_tree::LibraryTreeEvent::Navigate(path) => {
                    this.tree.request_navigation(path.clone());
                    cx.notify();
                }
                library_tree::LibraryTreeEvent::ToggleRegistration(path) => {
                    let registered = this.model.session.favorite_dirs.iter().any(|favorite| {
                        crate::util::path_eq::paths_equivalent_for_selection(
                            Path::new(favorite),
                            path,
                        )
                    });
                    if registered {
                        this.unregister_directory(path, cx);
                    } else {
                        this.model.pin_directory(path);
                        cx.notify();
                    }
                }
                library_tree::LibraryTreeEvent::OpenExplorer(path) => {
                    this.launch_shell_action(
                        file_actions::ShellAction::Explorer,
                        path.clone(),
                        "Explorer",
                        cx,
                    );
                }
                library_tree::LibraryTreeEvent::OpenFavoriteDirectory(path) => {
                    this.history_back.clear();
                    this.history_forward.clear();
                    let restore = LibraryNavigationEntry {
                        directory: path.clone(),
                        selected_path: None,
                        scroll_y: 0.0,
                    };
                    this.scan_with_restore(path.clone(), Some(restore), cx);
                }
                library_tree::LibraryTreeEvent::OpenFavoriteExplorer(path) => {
                    this.open_favorite_in_explorer(path, cx);
                }
                library_tree::LibraryTreeEvent::UnregisterFavoriteDirectory(path) => {
                    this.unregister_directory(path, cx);
                }
                library_tree::LibraryTreeEvent::ReorderFavoriteDirectory {
                    source,
                    destination,
                    after,
                } => this.reorder_favorite_directory_paths(source, destination, *after, cx),
            },
        ));
        let history_entity = this.history_entity.clone();
        this.history_entity_subscription = Some(cx.subscribe_in(
            &history_entity,
            window,
            |this, _, event: &library_history_entity::LibraryHistoryEvent, window, cx| match event {
                library_history_entity::LibraryHistoryEvent::SwitchView(view) => {
                    if this.model.session.history_view != *view {
                        this.model.switch_history_view(*view);
                        this.history_demand_key = None;
                        cx.notify();
                    }
                }
                library_history_entity::LibraryHistoryEvent::OpenPath(path) => {
                    this.open_history_path(path.clone(), window, cx);
                }
                library_history_entity::LibraryHistoryEvent::Scrolled => {
                    this.schedule_history_reconcile(
                        this.model.session.history_view,
                        Local::now().date_naive(),
                        this.app_settings.ui_language,
                        cx,
                    );
                }
                library_history_entity::LibraryHistoryEvent::ViewportMeasured(height) => {
                    this.update_history_viewport(*height, cx);
                }
            },
        ));
        let history_entity = this.history_entity.clone();
        this.history_entity_notify_observer =
            Some(cx.observe_in(&history_entity, window, |this, _, _, cx| {
                this.schedule_history_reconcile(
                    this.model.session.history_view,
                    Local::now().date_naive(),
                    this.app_settings.ui_language,
                    cx,
                );
            }));
        let filter_entity = this.filter_entity.clone();
        this.filter_entity_subscription = Some(cx.subscribe_in(
            &filter_entity,
            window,
            |this, _, event: &library_filter::LibraryFilterEvent, _, cx| match event {
                library_filter::LibraryFilterEvent::SetScope(scope) => {
                    this.set_scope(scope.clone(), cx);
                }
            },
        ));
        let toolbar_entity = this.toolbar_entity.clone();
        this.toolbar_entity_subscription = Some(cx.subscribe_in(
            &toolbar_entity,
            window,
            |this, _, event: &library_toolbar::LibraryToolbarEvent, window, cx| match event {
                library_toolbar::LibraryToolbarEvent::OpenSettings => {
                    this.open_settings(window, cx)
                }
                library_toolbar::LibraryToolbarEvent::ToggleLanguage => this.toggle_language(cx),
                library_toolbar::LibraryToolbarEvent::OpenAbout => this.open_about(window, cx),
                library_toolbar::LibraryToolbarEvent::SelectSortKey(key) => {
                    this.select_sort_key(key.clone(), cx)
                }
                library_toolbar::LibraryToolbarEvent::ToggleLeftPane => {
                    this.model.change_left_pane_visibility();
                    cx.notify();
                }
                library_toolbar::LibraryToolbarEvent::CycleHud => this.cycle_hud_mode(cx),
                library_toolbar::LibraryToolbarEvent::NavigateBack => this.navigate_backward(cx),
                library_toolbar::LibraryToolbarEvent::NavigateForward => this.navigate_forward(cx),
                library_toolbar::LibraryToolbarEvent::NavigateParent => this.navigate_parent(cx),
                library_toolbar::LibraryToolbarEvent::Reload => this.reload_library_and_tree(cx),
                library_toolbar::LibraryToolbarEvent::SetViewerOpenMode(mode) => {
                    this.set_viewer_open_mode(*mode, cx)
                }
                library_toolbar::LibraryToolbarEvent::RunExternalTool(index) => {
                    this.run_external_tool_for_selection(*index, cx);
                }
                library_toolbar::LibraryToolbarEvent::ReverseSort => this.reverse_sort(cx),
                library_toolbar::LibraryToolbarEvent::ClearKeyword => {
                    this.clear_library_keyword_from_toolbar(window, cx)
                }
                library_toolbar::LibraryToolbarEvent::NavigateDirectory(path) => {
                    this.navigate_directory(path.clone(), cx)
                }
                library_toolbar::LibraryToolbarEvent::ClearScope => {
                    this.set_scope(LibraryScope::Any, cx)
                }
                library_toolbar::LibraryToolbarEvent::BeginPathEdit => {
                    this.begin_path_edit(window, cx)
                }
            },
        ));
        this.presentation_bounds_subscription =
            Some(cx.observe_window_bounds(window, |this, window, cx| {
                this.publish_library_presentation_inputs(window, cx)
            }));
        this.listen_thumbnails(rx, window, cx);
        this.listen_external_results(external_rx, cx);
        this.listen_tree_results(tree_wake_rx, cx);
        this.listen_directory_changes(directory_watch_rx, cx);
        this.listen_settings_changes(cx);
        this.listen_ipc(ipc_rx, cx);
        let root = this.model.root.clone();
        if !root.as_os_str().is_empty() {
            this.scan(root, cx);
        }
        this.publish_library_presentation_inputs(window, cx);
        let weak = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            let should_close = weak
                .update(cx, |this, cx| this.prepare_close(window, cx))
                .unwrap_or(true);
            if should_close {
                // Keep WM_CLOSE from letting DefWindowProc destroy the HWND
                // before GPUI removes the window and runs its native teardown.
                crate::platform::close_window(window, cx);
            }
            false
        });
        let library_focus = this.focus.clone();
        window.defer(cx, move |window, cx| window.focus(&library_focus, cx));
        this
    }

    pub(super) fn save_settings_before_close(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let latest = self
            .pending_settings_panel_reload
            .take()
            .unwrap_or_else(|| self.app_settings.clone());
        let settings = if let Some(panel) = self.settings_panel.clone() {
            panel.update(cx, |panel, cx| {
                panel.reconcile_for_library_close(latest.clone(), window, cx)
            })
        } else {
            latest
        };
        self.install_app_settings(settings.clone(), cx);

        if let Err(error) = settings.save_with_resources(&self.resources) {
            self.status = format!("Failed to save settings: {error}");
            if let Some(panel) = self.settings_panel.clone() {
                let error = error.clone();
                panel.update(cx, |panel, cx| {
                    panel.note_library_close_save_failure(error, cx)
                });
            }
            cx.notify();
            return false;
        }

        let settings = AppSettings::load_with_resources(&self.resources);
        self.install_app_settings(settings, cx);
        true
    }

    fn prepare_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.save_settings_before_close(window, cx) {
            return false;
        }
        if self.pending_confirmation.is_some() {
            return false;
        }
        if self.added_history_save_failed && !self.added_history_save_running {
            if self.added_history_store.has_pending_save() {
                self.pending_confirmation = Some(LibraryConfirmation::AddedHistorySaveFailed);
                self.confirmation_choice = LibraryConfirmationChoice::Confirm;
                cx.notify();
                return false;
            }
            self.added_history_save_failed = false;
            self.added_history_failed_stamp = None;
        }
        if self.added_history_save_running || self.added_history_store.has_pending_save() {
            self.close_after_added_history_save = true;
            self.schedule_added_history_save(cx);
            return false;
        }
        true
    }

    pub(super) fn scan(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.scan_with_restore(path, None, cx);
    }

    pub(super) fn reload_current_directory(&mut self, cx: &mut Context<Self>) {
        let path = self.model.root.clone();
        self.scan_with_options(path, None, true, cx);
    }

    pub(super) fn reload_library_and_tree(&mut self, cx: &mut Context<Self>) {
        let path = self.model.root.clone();
        self.scan_with_options(path.clone(), None, true, cx);
        self.tree.reload_current(Some(&path));
        cx.notify();
    }

    pub(super) fn invalidate_diff_scan(&mut self) {
        self.diff_scan_generation = self.diff_scan_generation.saturating_add(1);
        self.diff_scan_running = false;
        self.pending_manual_reload_restore = None;
        self.model.is_scanning = self.async_load_running || self.diff_scan_running;
    }

    pub(super) fn start_pending_source_changed_refresh(&mut self, cx: &mut Context<Self>) {
        let Some(pending_dir) = self.pending_source_changed_refresh.take() else {
            return;
        };
        if !crate::util::path_eq::paths_equivalent_for_selection(
            pending_dir.as_path(),
            self.model.root.as_path(),
        ) {
            return;
        }
        if self.async_load_running || self.diff_scan_running {
            self.pending_source_changed_refresh = Some(pending_dir);
            return;
        }
        self.reload_current_directory(cx);
    }

    pub(super) fn scan_with_restore(
        &mut self,
        path: PathBuf,
        restore: Option<LibraryNavigationEntry>,
        cx: &mut Context<Self>,
    ) {
        self.scan_with_options(path, restore, false, cx);
    }
}
