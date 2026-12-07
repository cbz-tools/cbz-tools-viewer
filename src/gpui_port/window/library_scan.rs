use super::*;
use crate::infra::worker::{StorageMedium, detect_storage_medium_cached};
pub(super) struct ScanSelectionRestorePlan {
    pub(super) selected_paths: Option<(HashSet<PathBuf>, Option<PathBuf>, Option<PathBuf>)>,
    pub(super) restore: Option<LibraryNavigationEntry>,
    pub(super) manual_reload_restore: Option<(Option<PathBuf>, f32)>,
    pub(super) fresh_directory_load: bool,
    pub(super) refresh_same_directory: bool,
    pub(super) epoch: u64,
}

pub(super) struct SuccessfulScan {
    pub(super) root: PathBuf,
    pub(super) scanned: crate::infra::fs::scanner::ScannedDir,
    pub(super) preserve_same_directory_state: bool,
    pub(super) refresh_same_directory: bool,
    pub(super) scan_memo_epoch: u64,
    pub(super) epoch: u64,
    pub(super) operation_generation: u64,
    pub(super) fresh_directory_load: bool,
}

impl LibraryWindow {
    pub(super) fn scan_with_options(
        &mut self,
        path: PathBuf,
        restore: Option<LibraryNavigationEntry>,
        manual_reload: bool,
        cx: &mut Context<Self>,
    ) {
        let path = crate::infra::fs::normalize_dir_path(path);
        self.pending_path_input_selection = None;
        let same_directory = crate::util::path_eq::paths_equivalent_for_selection(
            self.model.root.as_path(),
            path.as_path(),
        );
        let fresh_directory_load = !manual_reload
            && (restore.is_some() || !same_directory || self.model.scan_generation == 0);
        let preserve_same_directory_state = same_directory && !fresh_directory_load;
        let initial_session_selection =
            (same_directory && self.model.scan_generation == 0 && restore.is_none())
                .then(|| self.model.session.selected_path.clone())
                .flatten();
        let refresh_same_directory =
            preserve_same_directory_state && restore.is_none() && self.model.scan_generation > 0;
        if manual_reload || fresh_directory_load {
            self.pending_source_changed_refresh = None;
        }
        if manual_reload {
            self.thumbnail_store.clear_history_load_state();
        }
        self.scan_generation = self.scan_generation.saturating_add(1);
        let epoch = self.scan_generation;
        let operation_generation = if fresh_directory_load {
            self.async_load_generation = self.async_load_generation.saturating_add(1);
            self.async_load_running = true;
            self.invalidate_diff_scan();
            self.async_load_generation
        } else {
            self.diff_scan_generation = self.diff_scan_generation.saturating_add(1);
            self.diff_scan_running = true;
            self.diff_scan_generation
        };
        self.model.is_scanning = self.async_load_running || self.diff_scan_running;
        if let Some(restore) = restore {
            self.pending_scan_restore = Some((epoch, restore));
        } else if fresh_directory_load {
            // Public keeps pending_after_load until a full async load succeeds.
            // A failed load therefore carries its restore intent into the next
            // full load, while same-directory refreshes leave it pending.
            self.pending_scan_restore = self
                .pending_scan_restore
                .take()
                .map(|(_, restore)| (epoch, restore));
        }
        self.pending_manual_reload_restore = manual_reload.then(|| {
            let scroll_y = (-(self.grid_scroll.offset().y / px(1.))).max(0.0);
            let selected_path = self.model.primary.as_ref().and_then(|primary| {
                self.model
                    .visible
                    .iter()
                    .filter_map(|&index| self.model.entries.get(index))
                    .find(|entry| LibraryModel::selection_id(entry).as_ref() == Some(primary))
                    .map(|entry| entry.path().to_path_buf())
            });
            (operation_generation, selected_path, scroll_y)
        });
        self.status = format!("Scanning {}", path.display());
        let mut preview_notified = false;
        if fresh_directory_load {
            preview_notified = self.stop_preview(cx);
            self.model.begin_directory_load(path.clone());
            if initial_session_selection.is_some() {
                self.model.session.selected_path = initial_session_selection;
            }
            self.directory_watcher.set_path(Some(path.as_path()));
            self.thumbnail_store.clear_display_demand();
            self.thumbnail_store.clear_visible_artifacts();
            self.thumbnail_store.clear_prefetch_artifacts();
            self.thumbnail_store.clear_transient_thumbnail_requests();
            self.thumb_worker.set_visible_artifact_ids(HashSet::new());
            self.thumb_worker.set_prefetch_artifact_ids(HashSet::new());
            self.clear_thumbnails(cx);
            self.clear_failed_thumbnails();
            self.thumbnail_store.clear_force_reload_requests();
            self.thumb_worker.clear_pending_tasks();
            self.cancel_background_thumbnail_job_preparation();
        }
        let scan_memo_epoch = self.model.static_page_map_memo_epoch();
        let previous_page_counts = if preserve_same_directory_state {
            self.model.static_page_map_memo_snapshot()
        } else {
            HashMap::new()
        };
        if !preview_notified {
            cx.notify();
        }
        cx.spawn(async move |weak: WeakEntity<Self>, cx: &mut AsyncApp| {
            let task = cx.background_spawn(async move {
                // The Windows storage probe can enter the COM message pump.
                let medium = detect_storage_medium_cached(&path);
                let scan_root = path.clone();
                let result = scan_dir_with_hot_path_indexes(&path, &previous_page_counts)
                    .map(|scanned| {
                        (
                            path,
                            scanned,
                            preserve_same_directory_state,
                            refresh_same_directory,
                            scan_memo_epoch,
                        )
                    })
                    .map_err(|e| format!("Library scan failed: {e:#}"));
                (result, (scan_root, medium))
            });
            let (result, scan_source) = task.await;
            let _ = weak.update(cx, |this, cx| {
                Self::apply_scan_completion(
                    this,
                    result,
                    scan_source,
                    epoch,
                    operation_generation,
                    fresh_directory_load,
                    cx,
                );
            });
        })
        .detach();
    }

    pub(super) fn apply_scan_completion(
        this: &mut Self,
        result: std::result::Result<
            (
                PathBuf,
                crate::infra::fs::scanner::ScannedDir,
                bool,
                bool,
                u64,
            ),
            String,
        >,
        scan_source: (PathBuf, StorageMedium),
        epoch: u64,
        operation_generation: u64,
        fresh_directory_load: bool,
        cx: &mut Context<Self>,
    ) {
        let operation_generation_is_current = if fresh_directory_load {
            this.async_load_generation == operation_generation
        } else {
            this.diff_scan_generation == operation_generation
        };
        if !operation_generation_is_current {
            return;
        }
        let (scan_root, medium) = scan_source;
        let root_is_current = !this.model.root.as_os_str().is_empty()
            && crate::util::path_eq::paths_equivalent_for_selection(
                this.model.root.as_path(),
                scan_root.as_path(),
            );
        if !root_is_current {
            if fresh_directory_load {
                this.async_load_running = false;
            } else {
                this.diff_scan_running = false;
            }
            this.model.is_scanning = this.async_load_running || this.diff_scan_running;
            return;
        }
        if this.scan_generation == epoch {
            this.thumb_worker
                .update_global_goal_for_library(&scan_root, medium);
        }
        if fresh_directory_load {
            this.async_load_running = false;
        } else {
            this.diff_scan_running = false;
        }
        this.model.is_scanning = this.async_load_running || this.diff_scan_running;
        match result {
            Ok((
                root,
                scanned,
                preserve_same_directory_state,
                refresh_same_directory,
                scan_memo_epoch,
            )) => Self::apply_successful_scan(
                this,
                SuccessfulScan {
                    root,
                    scanned,
                    preserve_same_directory_state,
                    refresh_same_directory,
                    scan_memo_epoch,
                    epoch,
                    operation_generation,
                    fresh_directory_load,
                },
                cx,
            ),
            Err(err) => {
                if this
                    .pending_path_input_selection
                    .as_ref()
                    .is_some_and(|(generation, _)| *generation == epoch)
                {
                    this.pending_path_input_selection = None;
                }
                this.directory_watcher
                    .set_path(Some(this.model.root.as_path()));
                this.status = err;
            }
        }
        cx.notify();
        this.start_pending_source_changed_refresh(cx);
    }
    pub(super) fn apply_successful_scan(
        this: &mut Self,
        result: SuccessfulScan,
        cx: &mut Context<Self>,
    ) {
        let SuccessfulScan {
            root,
            scanned,
            preserve_same_directory_state,
            refresh_same_directory,
            scan_memo_epoch,
            epoch,
            operation_generation,
            fresh_directory_load,
        } = result;
        this.page_map_failure_cache
            .retain(|book_id, (revision, _)| {
                scanned
                    .source_snapshots
                    .get(book_id)
                    .is_some_and(|snapshot| {
                        *revision
                            == SourceRevision::from_file_state(snapshot.size, snapshot.modified)
                    })
            });
        this.page_map_failure_revision = this.page_map_failure_revision.wrapping_add(1);
        let scan_changed = !refresh_same_directory
            || scan_has_entry_changes(
                &this.model.entries,
                &scanned.entries,
                &this.model.source_snapshots,
                &scanned.source_snapshots,
            );
        let scanned_kind_by_id = scanned
            .entries
            .iter()
            .filter_map(|entry| {
                LibraryModel::selection_id(entry).map(|id| (id, std::mem::discriminant(entry)))
            })
            .collect::<HashMap<_, _>>();
        let scanned_video_ids = scanned
            .entries
            .iter()
            .filter_map(|entry| {
                matches!(entry, LibraryEntry::VideoFile(_))
                    .then(|| LibraryModel::selection_id(entry))
                    .flatten()
            })
            .collect::<HashSet<_>>();
        let manual_reload_pending = this
            .pending_manual_reload_restore
            .as_ref()
            .is_some_and(|(generation, _, _)| *generation == operation_generation);
        let selection_restore =
            if preserve_same_directory_state && scan_changed && !manual_reload_pending {
                let selected_paths = this.selected_paths().into_iter().collect();
                let primary_path = this.model.primary.as_ref().and_then(|primary| {
                    this.model
                        .visible
                        .iter()
                        .filter_map(|index| this.model.entries.get(*index))
                        .find(|entry| LibraryModel::selection_id(entry).as_ref() == Some(primary))
                        .map(|entry| entry.path().to_path_buf())
                });
                let anchor_path = this.model.anchor.as_ref().and_then(|anchor| {
                    this.model
                        .visible
                        .iter()
                        .filter_map(|index| this.model.entries.get(*index))
                        .find(|entry| LibraryModel::selection_id(entry).as_ref() == Some(anchor))
                        .map(|entry| entry.path().to_path_buf())
                });
                Some((selected_paths, primary_path, anchor_path))
            } else {
                None
            };
        let preview_rearm = refresh_same_directory
            .then(|| {
                this.preview
                    .target
                    .clone()
                    .or_else(|| this.preview.hovered.clone())
                    .and_then(|id| {
                        let old_revision = this.model.source_snapshots.get(&id);
                        let new_revision = scanned.source_snapshots.get(&id);
                        let revision_changed = match (old_revision, new_revision) {
                            (Some(old), Some(new)) => {
                                old.path.as_ref() != new.path.as_ref()
                                    || old.size != new.size
                                    || old.modified != new.modified
                            }
                            (None, None) => false,
                            _ => true,
                        };
                        let old_kind = this
                            .model
                            .entry_for_selection(&id)
                            .map(std::mem::discriminant);
                        let new_kind = scanned_kind_by_id.get(&id).copied();
                        let page_count_changed = scan_memo_epoch
                            == this.model.static_page_map_memo_epoch()
                            && this.model.static_page_counts.get(&id)
                                != scanned.static_page_counts.get(&id);
                        (revision_changed || old_kind != new_kind || page_count_changed)
                            .then(|| (id, this.preview.pointer_context.clone()))
                    })
            })
            .flatten();
        if preview_rearm.is_some() {
            this.stop_preview(cx);
        }
        let old_snapshots = std::mem::take(&mut this.model.source_snapshots);
        let changed_ids = old_snapshots
            .iter()
            .filter_map(|(id, old)| {
                let is_changed = scanned.source_snapshots.get(id).is_none_or(|new| {
                    old.size != new.size
                        || old.modified != new.modified
                        || old.path.as_ref() != new.path.as_ref()
                });
                is_changed.then_some(id.clone())
            })
            .collect::<Vec<_>>();
        let changed_source_ids = changed_ids
            .iter()
            .cloned()
            .chain(
                scanned
                    .source_snapshots
                    .keys()
                    .filter(|id| !old_snapshots.contains_key(*id))
                    .cloned(),
            )
            .collect::<Vec<_>>();
        let full_background_job_rebuild = !refresh_same_directory;
        if preserve_same_directory_state {
            for id in scanned.source_snapshots.keys() {
                if !old_snapshots.contains_key(id) {
                    this.thumbnail_store.clear_display_request_stale(id);
                }
            }
            for id in &changed_ids {
                if !scanned.source_snapshots.contains_key(id) {
                    // Retire thumbnail requests submitted before the scan observed
                    // the removal, including requests submitted after a rename.
                    this.thumb_worker.invalidate_book_thumbnail(id.clone());
                }
                this.remove_cached_thumbnail(id, cx);
                this.thumbnail_store.clear_ready(id);
                this.thumbnail_store.clear_loading(id);
                this.thumbnail_store.clear_video_request(id);
                this.set_thumbnail_failure(id, false);
                if !scanned_video_ids.contains(id) {
                    this.thumbnail_store.set_force_reload(id.clone(), true);
                }
            }
        } else if !fresh_directory_load {
            this.stop_preview(cx);
            this.model.begin_directory_load(root.clone());
            this.cancel_background_thumbnail_job_preparation();
            this.thumbnail_store.clear_display_demand();
            this.thumbnail_store.clear_visible_artifacts();
            this.thumbnail_store.clear_prefetch_artifacts();
            this.thumbnail_store.clear_transient_thumbnail_requests();
            this.thumb_worker.set_visible_artifact_ids(HashSet::new());
            this.thumb_worker.set_prefetch_artifact_ids(HashSet::new());
            this.clear_thumbnails(cx);
            this.clear_failed_thumbnails();
            this.thumbnail_store.clear_force_reload_requests();
        }
        this.model.root = root.clone();
        this.directory_watcher.set_path(Some(root.as_path()));
        this.model.source_snapshots = scanned.source_snapshots;
        this.model
            .apply_scanned_static_page_map_counts(scanned.static_page_counts, scan_memo_epoch);
        this.thumbnail_store
            .retain_force_reload_for_existing_sources(|id| {
                this.model.source_snapshots.contains_key(id)
            });
        let restore = fresh_directory_load
            .then(|| {
                this.pending_scan_restore
                    .take()
                    .filter(|(generation, _)| *generation == epoch)
                    .map(|(_, restore)| restore)
            })
            .flatten();
        let manual_reload_restore = (!fresh_directory_load)
            .then(|| this.pending_manual_reload_restore.take())
            .flatten()
            .filter(|(generation, _, _)| *generation == operation_generation)
            .map(|(_, selected_path, scroll_y)| (selected_path, scroll_y));
        Self::restore_scan_selection(
            this,
            root,
            scanned.entries,
            scan_changed,
            ScanSelectionRestorePlan {
                selected_paths: selection_restore,
                restore,
                manual_reload_restore,
                fresh_directory_load,
                refresh_same_directory,
                epoch,
            },
        );
        Self::finish_successful_scan(
            this,
            scan_changed,
            refresh_same_directory,
            full_background_job_rebuild,
            changed_source_ids,
            preview_rearm,
            cx,
        );
    }
    pub(super) fn restore_scan_selection(
        this: &mut Self,
        root: PathBuf,
        entries: Vec<LibraryEntry>,
        scan_changed: bool,
        plan: ScanSelectionRestorePlan,
    ) {
        this.model.session.last_dir = Some(root.to_string_lossy().into_owned());
        if plan.restore.is_some() {
            this.model.replace_entries(entries);
            this.model.clear_selection();
            this.model.set_scope(LibraryScope::Any);
            this.model.set_filter(String::new());
            this.pending_search_input_value = Some(String::new());
        } else if scan_changed {
            this.model.replace_entries(entries);
            this.model.rebuild_visible();
        }
        if let Some((selected_paths, primary_path, anchor_path)) = plan.selected_paths.as_ref() {
            this.model.restore_selection_by_paths(
                selected_paths,
                primary_path.as_deref(),
                anchor_path.as_deref(),
            );
        }
        if !plan.refresh_same_directory {
            let restore_first_visible_on_missing_session_path =
                plan.restore.is_none() && this.model.session.selected_path.is_some();
            let selected_path = if let Some(restore) = plan.restore.as_ref() {
                this.model.session.selected_path = restore
                    .selected_path
                    .as_ref()
                    .map(|path| path.to_string_lossy().into_owned());
                this.model.session.grid_scroll_y = restore.scroll_y;
                this.grid_scroll
                    .set_offset(point(px(0.), px(-restore.scroll_y)));
                restore.selected_path.clone()
            } else {
                this.model
                    .session
                    .selected_path
                    .as_deref()
                    .map(PathBuf::from)
            };
            if let Some(selected_path) = selected_path {
                if let Some(at) = this.model.visible.iter().position(|index| {
                    crate::util::path_eq::paths_equivalent_for_selection(
                        this.model.entries[*index].path(),
                        &selected_path,
                    )
                }) {
                    this.select_at(at, false, false);
                } else {
                    this.model.session.selected_path = None;
                    if restore_first_visible_on_missing_session_path
                        && this.model.visible_count() > 0
                    {
                        this.select_at(0, false, false);
                    }
                }
            }
        }
        if let Some((generation, path)) = this.pending_path_input_selection.take()
            && generation == plan.epoch
        {
            this.pending_navigation_selection = Some(path);
        }
        if plan.fresh_directory_load
            && let Some(target) = this.pending_drop_select.take()
            && let Some(at) = this.model.visible.iter().position(|index| {
                this.model.entries.get(*index).is_some_and(|entry| {
                    matches!(entry, LibraryEntry::Archive(_)) && entry.path() == target.as_path()
                })
            })
        {
            this.model.select_at(at, false, false);
            this.pending_navigation_selection = Some(target);
        }
        if let Some((selected_path, scroll_y)) = plan.manual_reload_restore {
            this.model.clear_selection();
            if let Some(selected_path) = selected_path
                && let Some(at) = this.model.visible.iter().position(|&index| {
                    this.model.entries.get(index).is_some_and(|entry| {
                        crate::util::path_eq::paths_equivalent_for_selection(
                            entry.path(),
                            selected_path.as_path(),
                        )
                    })
                })
            {
                this.select_at(at, false, false);
            }
            this.sync_selected_path();
            this.model.session.grid_scroll_y = scroll_y;
            this.grid_scroll.set_offset(point(px(0.), px(-scroll_y)));
        }
        this.model.scan_generation = this.model.scan_generation.wrapping_add(1);
    }

    pub(super) fn finish_successful_scan(
        this: &mut Self,
        scan_changed: bool,
        refresh_same_directory: bool,
        full_background_job_rebuild: bool,
        changed_source_ids: Vec<BookId>,
        preview_rearm: Option<(BookId, Option<PreviewPointerContext>)>,
        cx: &mut Context<Self>,
    ) {
        if full_background_job_rebuild {
            this.replace_background_thumbnail_jobs(cx);
        } else if refresh_same_directory {
            for id in changed_source_ids {
                this.update_background_thumbnail_job_for(&id, cx);
            }
        }
        if let Some((id, pointer_context)) = preview_rearm {
            if let Some(context) = pointer_context {
                this.refresh_hover_preview_at_pointer(context.screen_x, context.screen_y, cx);
            } else {
                this.rearm_hovered_preview(id, pointer_context, cx);
            }
        } else if refresh_same_directory
            && scan_changed
            && let Some(context) = this.preview.pointer_context.as_ref()
        {
            this.refresh_hover_preview_after_scan(context.screen_x, context.screen_y, cx);
        }
        this.status = format!("{} entries", this.model.visible_count());
    }

    pub(super) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_panel.is_none() {
            let library = cx.entity().downgrade();
            let return_focus = self.focus.clone();
            self.settings_panel = Some(cx.new(|cx| {
                crate::gpui_port::settings_window::SettingsWindow::new(
                    window,
                    cx,
                    Some(library),
                    Some(return_focus),
                )
            }));
        }
        cx.notify();
    }

    pub(super) fn install_app_settings(
        &mut self,
        mut settings: AppSettings,
        cx: &mut Context<Self>,
    ) {
        let previous_library_view = self.app_settings.library_view_mode;
        let library_view_changed =
            self.app_settings.library_view_mode != settings.library_view_mode;
        let entering_details =
            settings.library_view_mode == crate::domain::app_settings::LibraryViewMode::Details;
        match settings.library_view_mode {
            crate::domain::app_settings::LibraryViewMode::CardsHudOn => {
                settings.library_hud_mode = LibraryHudMode::On;
            }
            crate::domain::app_settings::LibraryViewMode::CardsHudOff => {
                settings.library_hud_mode = LibraryHudMode::Off;
            }
            crate::domain::app_settings::LibraryViewMode::Details => {}
        }
        if self.app_settings.theme_name != settings.theme_name {
            self.history_theme_revision = self.history_theme_revision.wrapping_add(1);
        }
        let preview_geometry_changed = self.app_settings.thumb_display_w
            != settings.thumb_display_w
            || self.app_settings.library_hud_mode != settings.library_hud_mode
            || self.app_settings.library_hud_font_level != settings.library_hud_font_level;
        if self.app_settings.external_tools != settings.external_tools {
            self.external_tool_feedback = None;
            self.external_tool_config_epoch = self.external_tool_config_epoch.wrapping_add(1);
        }
        if self.app_settings.resume_from_last_reading_position
            != settings.resume_from_last_reading_position
        {
            self.model
                .set_navigation_resume(settings.resume_from_last_reading_position);
        }
        self.app_settings = settings;
        if library_view_changed {
            self.position_scroll_for_library_view(
                previous_library_view,
                self.app_settings.library_view_mode,
            );
            self.visible_artifact_demand_key = None;
            self.grid_row_sizes = None;
            if entering_details {
                self.clear_card_thumbnail_display_demand();
                self.publish_empty_card_priority_sets();
                self.ctrl_wheel_delta = 0;
                self.ctrl_wheel_pointer = None;
                self.stop_preview(cx);
            }
        }
        if preview_geometry_changed {
            if self.app_settings.library_view_mode
                == crate::domain::app_settings::LibraryViewMode::Details
            {
                self.stop_preview(cx);
            } else {
                let pointer_position = self
                    .preview
                    .pointer_context
                    .as_ref()
                    .map(|context| (context.screen_x, context.screen_y));
                if let Some((x, y)) = pointer_position {
                    self.refresh_hover_preview_after_scan(x, y, cx);
                } else if self.preview.target.is_some() || self.preview.hovered.is_some() {
                    self.stop_preview(cx);
                }
            }
        }
        self.settings_revision = std::fs::metadata(AppSettings::settings_path())
            .ok()
            .and_then(|metadata| Some((metadata.modified().ok()?, metadata.len())));
        cx.notify();
    }

    pub(super) fn reload_settings(&mut self, cx: &mut Context<Self>) {
        let settings = AppSettings::load_with_resources(&self.resources);
        if self.settings_panel.is_some() {
            self.pending_settings_panel_reload = Some(settings.clone());
        }
        self.install_app_settings(settings, cx);
    }

    pub(in crate::gpui_port) fn apply_settings_from_settings_window(
        &mut self,
        base: AppSettings,
        settings: AppSettings,
        cx: &mut Context<Self>,
    ) {
        let mut merged = self.app_settings.clone();
        crate::gpui_port::settings_window::merge_settings_edits(&base, &settings, &mut merged);
        self.install_app_settings(merged, cx);
    }

    pub(in crate::gpui_port) fn replace_settings_from_settings_window(
        &mut self,
        settings: AppSettings,
        cx: &mut Context<Self>,
    ) {
        self.install_app_settings(settings, cx);
    }

    pub(super) fn cycle_hud_mode(&mut self, cx: &mut Context<Self>) {
        let next = self.app_settings.library_view_mode.next();
        self.set_library_view_mode(next);
        if next == crate::domain::app_settings::LibraryViewMode::Details {
            self.stop_preview(cx);
        } else if let Some(context) = self.preview.pointer_context.as_ref() {
            self.refresh_hover_preview_after_scan(context.screen_x, context.screen_y, cx);
        } else if self.preview.target.is_some() || self.preview.hovered.is_some() {
            self.stop_preview(cx);
        }
        if let Err(error) = self.app_settings.save_with_resources(&self.resources) {
            self.status = format!("Failed to save settings: {error}");
        }
        self.settings_revision = std::fs::metadata(AppSettings::settings_path())
            .ok()
            .and_then(|metadata| Some((metadata.modified().ok()?, metadata.len())));
        cx.notify();
    }

    fn set_library_view_mode(&mut self, mode: crate::domain::app_settings::LibraryViewMode) {
        let previous = self.app_settings.library_view_mode;
        if previous == mode {
            return;
        }
        self.position_scroll_for_library_view(previous, mode);
        self.app_settings.library_view_mode = mode;
        match mode {
            crate::domain::app_settings::LibraryViewMode::CardsHudOn => {
                self.app_settings.library_hud_mode = LibraryHudMode::On;
            }
            crate::domain::app_settings::LibraryViewMode::CardsHudOff => {
                self.app_settings.library_hud_mode = LibraryHudMode::Off;
            }
            crate::domain::app_settings::LibraryViewMode::Details => {}
        }
        self.visible_artifact_demand_key = None;
        self.grid_row_sizes = None;
        if mode == crate::domain::app_settings::LibraryViewMode::Details {
            self.clear_card_thumbnail_display_demand();
            self.publish_empty_card_priority_sets();
        }
    }

    fn position_scroll_for_library_view(
        &mut self,
        previous: crate::domain::app_settings::LibraryViewMode,
        mode: crate::domain::app_settings::LibraryViewMode,
    ) {
        let previous_is_cards = matches!(
            previous,
            crate::domain::app_settings::LibraryViewMode::CardsHudOn
                | crate::domain::app_settings::LibraryViewMode::CardsHudOff
        );
        let next_is_cards = matches!(
            mode,
            crate::domain::app_settings::LibraryViewMode::CardsHudOn
                | crate::domain::app_settings::LibraryViewMode::CardsHudOff
        );
        if previous_is_cards && next_is_cards {
            return;
        }
        let scroll_y = (-(self.grid_scroll.offset().y / px(1.))).max(0.0);
        let columns = self.columns.max(1);
        let anchor_item = match previous {
            crate::domain::app_settings::LibraryViewMode::Details => {
                (scroll_y / crate::gpui_port::window::LIBRARY_DETAILS_ROW_HEIGHT).floor() as usize
            }
            crate::domain::app_settings::LibraryViewMode::CardsHudOn
            | crate::domain::app_settings::LibraryViewMode::CardsHudOff => {
                let row = (scroll_y / self.grid_geometry.map_or(1.0, |g| g.row_pitch)) as usize;
                row.saturating_mul(columns)
            }
        };
        let target_y = match mode {
            crate::domain::app_settings::LibraryViewMode::Details => {
                anchor_item as f32 * crate::gpui_port::window::LIBRARY_DETAILS_ROW_HEIGHT
            }
            crate::domain::app_settings::LibraryViewMode::CardsHudOn
            | crate::domain::app_settings::LibraryViewMode::CardsHudOff => {
                (anchor_item / columns) as f32 * self.grid_geometry.map_or(1.0, |g| g.row_pitch)
            }
        };
        self.grid_scroll
            .set_offset(point(px(0.), px(-target_y.max(0.))));
    }

    pub(super) fn toggle_language(&mut self, cx: &mut Context<Self>) {
        self.app_settings.ui_language = match self.app_settings.ui_language {
            UiLanguage::English => UiLanguage::Japanese,
            UiLanguage::Japanese => UiLanguage::English,
        };
        if let Err(error) = self.app_settings.save_with_resources(&self.resources) {
            self.status = format!("Failed to save settings: {error}");
        }
        self.settings_revision = std::fs::metadata(AppSettings::settings_path())
            .ok()
            .and_then(|metadata| Some((metadata.modified().ok()?, metadata.len())));
        cx.notify();
    }

    pub(super) fn set_viewer_open_mode(&mut self, mode: ViewerOpenMode, cx: &mut Context<Self>) {
        if self.app_settings.viewer_open_mode == mode {
            return;
        }
        self.app_settings.viewer_open_mode = mode;
        if let Err(error) = self.app_settings.save_with_resources(&self.resources) {
            self.status = format!("Failed to save settings: {error}");
        }
        self.settings_revision = std::fs::metadata(AppSettings::settings_path())
            .ok()
            .and_then(|metadata| Some((metadata.modified().ok()?, metadata.len())));
        cx.notify();
    }

    pub(super) fn library_wheel(
        &mut self,
        event: &ScrollEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // This listener runs in window capture, before the dialog's scroll body.
        if window.has_active_dialog(cx) || !self.grid_scroll.bounds().contains(&event.position) {
            return;
        }
        let focus_is_outside_grid = window
            .focused(cx)
            .is_some_and(|_| !self.focus.contains_focused(window, cx));
        if self.has_modal_input_blocker()
            || focus_is_outside_grid
            || self.search.read(cx).focus_handle(cx).is_focused(window)
            || self
                .directory_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        {
            cx.stop_propagation();
            return;
        }
        let delta = match event.delta {
            ScrollDelta::Pixels(point) => point.y / px(1.),
            ScrollDelta::Lines(point) => point.y * 20.0,
        };
        let pointer_position = (event.position.x / px(1.), event.position.y / px(1.));
        if event.modifiers.control {
            cx.stop_propagation();
            if self.app_settings.library_view_mode
                == crate::domain::app_settings::LibraryViewMode::Details
            {
                return;
            }
            if delta == 0.0 {
                return;
            }
            if self.preview.pointer_scrubbing {
                self.refresh_hover_preview_at_pointer(pointer_position.0, pointer_position.1, cx);
            }
            let step = if delta > 0.0 { 1 } else { -1 };
            let next_delta = self.ctrl_wheel_delta.saturating_add(step);
            self.ctrl_wheel_delta = next_delta;
            let before = self.app_settings.clamped_display_w();
            if self.thumb_display_width_after_delta(next_delta) != before {
                self.ctrl_wheel_pointer = Some(pointer_position);
                cx.notify();
            } else {
                self.ctrl_wheel_delta = 0;
                self.ctrl_wheel_pointer = None;
            }
            return;
        }
        if delta == 0.0 {
            return;
        }
        let multiplier = self.app_settings.library_wheel_multiplier();
        cx.stop_propagation();
        let offset = self.grid_scroll.offset();
        let next_offset = point(offset.x, offset.y + px(delta * multiplier));
        let scroll_changed = next_offset != offset;
        if scroll_changed {
            self.grid_scroll.set_offset(next_offset);
        }
        self.refresh_hover_preview_at_pointer(pointer_position.0, pointer_position.1, cx);
        if !scroll_changed {
            return;
        }
        self.schedule_visible_artifact_reconcile(cx);
        cx.notify();
    }

    pub(in crate::gpui_port) fn clear_caches(
        &mut self,
        cx: &mut Context<Self>,
    ) -> std::result::Result<bool, ()> {
        self.thumb_worker.clear_cache_state();
        self.thumbnail_store.bump_thumbnail_cache_revision();
        self.history_reconcile_generation = self.history_reconcile_generation.wrapping_add(1);
        self.history_reconcile_scheduled = false;
        self.history_demand_key = None;
        self.visible_artifact_reconcile_generation =
            self.visible_artifact_reconcile_generation.wrapping_add(1);
        self.visible_artifact_reconcile_scheduled = false;
        self.visible_artifact_demand_key = None;
        self.thumbnail_store.clear_display_demand();
        self.thumbnail_store.clear_visible_artifacts();
        self.thumbnail_store.clear_prefetch_artifacts();
        self.thumb_worker.set_visible_artifact_ids(HashSet::new());
        self.thumb_worker.set_prefetch_artifact_ids(HashSet::new());
        self.clear_thumbnails(cx);
        self.thumbnail_store.clear_transient_thumbnail_requests();
        self.clear_failed_thumbnails();
        self.clear_history_thumbnails(cx);
        self.thumbnail_store.clear_history_load_state();
        self.model.invalidate_static_page_map_memo();
        self.page_map_failure_cache.clear();
        self.page_map_failure_revision = self.page_map_failure_revision.wrapping_add(1);
        self.stop_preview(cx);
        let result = {
            let _artifact_guard = self.artifact_gate.write();
            crate::infra::cache::clear_all_disk_caches()
        };
        self.replace_background_thumbnail_jobs(cx);
        self.schedule_visible_artifact_reconcile(cx);
        if self.model.session.left_pane_tab == LeftPaneTab::History {
            self.schedule_history_reconcile(
                self.model.session.history_view,
                Local::now().date_naive(),
                self.app_settings.ui_language,
                cx,
            );
        }
        cx.notify();
        result
    }

    pub(super) fn listen_settings_changes(&mut self, cx: &mut Context<Self>) {
        let path = AppSettings::settings_path();
        cx.spawn(async move |weak: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(900))
                    .await;
                let path = path.clone();
                let revision = cx
                    .background_spawn(async move {
                        std::fs::metadata(&path)
                            .ok()
                            .and_then(|metadata| Some((metadata.modified().ok()?, metadata.len())))
                    })
                    .await;
                if weak
                    .update(cx, |this, cx| {
                        if revision.is_some() && this.settings_revision != revision {
                            this.reload_settings(cx);
                        } else if this.settings_revision.is_some() && revision.is_none() {
                            this.settings_revision = None;
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn listen_directory_changes(
        &mut self,
        rx: mpsc::Receiver<()>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |weak: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut receiver = rx;
            let poll_interval = Duration::from_secs(3);
            let mut last_poll_at = Instant::now();
            loop {
                let timeout = poll_interval.saturating_sub(last_poll_at.elapsed());
                let (returned, event) = cx
                    .background_spawn(async move {
                        let event = receiver.recv_timeout(timeout);
                        (receiver, event)
                    })
                    .await;
                receiver = returned;
                if matches!(event, Err(mpsc::RecvTimeoutError::Disconnected)) {
                    break;
                }
                if last_poll_at.elapsed() < poll_interval {
                    continue;
                }
                last_poll_at = Instant::now();
                if weak
                    .update(cx, |this, cx| {
                        let root = this.model.root.clone();
                        if root.as_os_str().is_empty() {
                            this.directory_watcher.set_path(None);
                            return;
                        }
                        this.directory_watcher.set_path(Some(root.as_path()));

                        let modified = crate::infra::kind_group_store::last_modified();
                        if modified != this.kind_config_last_modified {
                            this.kind_config_last_modified = modified;
                            let preview_id = this
                                .preview
                                .target
                                .clone()
                                .or_else(|| this.preview.hovered.clone());
                            let pointer_context = this.preview.pointer_context.clone();
                            if this.model.refresh_groups().is_ok() {
                                this.stop_preview(cx);
                                if let Some(context) = pointer_context {
                                    this.refresh_hover_preview_at_pointer(
                                        context.screen_x,
                                        context.screen_y,
                                        cx,
                                    );
                                } else if let Some(id) = preview_id {
                                    this.rearm_hovered_preview(id, None, cx);
                                }
                            }
                            cx.notify();
                        }

                        if !this.model.is_scanning && this.directory_watcher.take_dirty() {
                            if !root.is_dir() {
                                return;
                            }
                            this.tree.refresh_current(Some(&root));
                            this.scan(root, cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn navigation_snapshot(&self) -> LibraryNavigationEntry {
        let scroll_y = -(self.grid_scroll.offset().y / px(1.));
        LibraryNavigationEntry {
            directory: self.model.root.clone(),
            selected_path: self
                .model
                .primary
                .as_ref()
                .and_then(|selected| {
                    self.model
                        .entries
                        .iter()
                        .find(|entry| LibraryModel::selection_id(entry).as_ref() == Some(selected))
                })
                .map(|entry| entry.path().to_path_buf()),
            scroll_y: if scroll_y.is_finite() {
                scroll_y.max(0.0)
            } else {
                0.0
            },
        }
    }

    pub(super) fn push_navigation_history(
        history: &mut Vec<LibraryNavigationEntry>,
        entry: LibraryNavigationEntry,
    ) {
        history.push(entry);
        if history.len() > 128 {
            history.remove(0);
        }
    }

    /// Match Original Library's directory, selection and scroll history,
    /// independent from the persisted reading history in SessionState.
    pub(super) fn navigate_directory(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if path == self.model.root {
            return;
        }
        if !self.model.root.as_os_str().is_empty() {
            let snapshot = self.navigation_snapshot();
            Self::push_navigation_history(&mut self.history_back, snapshot);
        }
        self.history_forward.clear();
        let restore = LibraryNavigationEntry {
            directory: path.clone(),
            selected_path: None,
            scroll_y: 0.0,
        };
        self.scan_with_restore(path, Some(restore), cx);
    }

    pub(super) fn navigate_backward(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.history_back.last().cloned() else {
            return;
        };
        self.history_back.pop();
        let snapshot = self.navigation_snapshot();
        Self::push_navigation_history(&mut self.history_forward, snapshot);
        self.scan_with_restore(target.directory.clone(), Some(target), cx);
    }

    pub(super) fn navigate_forward(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.history_forward.last().cloned() else {
            return;
        };
        self.history_forward.pop();
        let snapshot = self.navigation_snapshot();
        Self::push_navigation_history(&mut self.history_back, snapshot);
        self.scan_with_restore(target.directory.clone(), Some(target), cx);
    }

    pub(super) fn navigate_parent(&mut self, cx: &mut Context<Self>) {
        let parent = self.model.root.parent().map(|p| p.to_path_buf());
        if let Some(parent) = parent {
            self.navigate_directory(parent, cx);
        }
    }

    pub(super) fn begin_path_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.model.root.to_string_lossy().into_owned();
        self.directory_input.update(cx, |state, cx| {
            state.set_value(path, window, cx);
        });
        self.path_editing = true;
        let input = self.directory_input.clone();
        window.defer(cx, move |window, cx| {
            let focus = input.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
            input.update(cx, |state, cx| state.select_all(window, cx));
        });
        cx.notify();
    }

    pub(super) fn cancel_path_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_path_edit(window, cx, true);
    }

    pub(super) fn cancel_path_edit_after_blur(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.finish_path_edit(window, cx, false);
    }

    pub(super) fn finish_path_edit(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        restore_focus: bool,
    ) {
        self.path_editing = false;
        let path = self.model.root.to_string_lossy().into_owned();
        self.directory_input.update(cx, |state, cx| {
            state.set_value(path, window, cx);
        });
        if restore_focus {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    pub(super) fn navigate_to_directory_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let raw = self.directory_input.read(cx).value().to_string();
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            self.status = "Path not found".into();
            cx.notify();
            return;
        }
        let path = PathBuf::from(trimmed);
        if path.is_dir() {
            let path = crate::infra::fs::normalize_dir_path(path);
            self.path_editing = false;
            window.focus(&self.focus, cx);
            self.navigate_directory(path, cx);
            return;
        }
        if path.is_file() {
            if !crate::util::archive_path::is_supported_archive_path(&path) {
                self.status = "Unsupported file type".into();
                cx.notify();
                return;
            }
            let target = crate::infra::fs::normalize_dir_path(path.clone());
            let Some(parent) = path.parent().map(PathBuf::from) else {
                self.status = "Path not found".into();
                cx.notify();
                return;
            };
            let parent = crate::infra::fs::normalize_dir_path(parent);
            self.path_editing = false;
            window.focus(&self.focus, cx);
            if crate::util::path_eq::paths_equivalent_for_selection(&self.model.root, &parent) {
                if let Some(at) = self.model.visible.iter().position(|index| {
                    self.model.entries.get(*index).is_some_and(|entry| {
                        crate::util::path_eq::paths_equivalent_for_selection(entry.path(), &target)
                    })
                }) {
                    self.select_at_and_reveal(at, false, window, cx);
                }
                cx.notify();
                return;
            }
            if !self.model.root.as_os_str().is_empty() {
                let snapshot = self.navigation_snapshot();
                Self::push_navigation_history(&mut self.history_back, snapshot);
            }
            self.history_forward.clear();
            let restore = LibraryNavigationEntry {
                directory: parent.clone(),
                selected_path: Some(target.clone()),
                scroll_y: 0.0,
            };
            self.scan_with_restore(parent, Some(restore), cx);
            self.pending_path_input_selection = Some((self.scan_generation, target));
            return;
        }
        self.status = "Path not found".into();
        cx.notify();
    }

    pub(super) fn select_sort_key(
        &mut self,
        key: crate::domain::sort::SortKey,
        cx: &mut Context<Self>,
    ) {
        let order = self.model.sort_order;
        self.model.set_sort(key, order);
        if let Some(context) = self.preview.pointer_context.clone() {
            self.refresh_hover_preview_after_scan(context.screen_x, context.screen_y, cx);
        } else if self.preview.target.is_some() || self.preview.hovered.is_some() {
            self.stop_preview(cx);
        }
        cx.notify();
    }

    pub(super) fn scan_after_external_drop(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let pending_restore = self.pending_scan_restore.clone();
        let restore = LibraryNavigationEntry {
            directory: path.clone(),
            selected_path: None,
            scroll_y: 0.0,
        };
        self.scan_with_restore(path, Some(restore), cx);
        if let Some((_, restore)) = pending_restore {
            self.pending_scan_restore = Some((self.scan_generation, restore));
        }
    }

    pub(super) fn handle_external_drop(&mut self, paths: &ExternalPaths, cx: &mut Context<Self>) {
        let Some(path) = paths.paths().first().cloned() else {
            return;
        };
        if path.is_dir() {
            self.pending_drop_select = None;
            self.history_back.clear();
            self.history_forward.clear();
            let path = crate::infra::fs::normalize_dir_path(path);
            self.scan_after_external_drop(path, cx);
        } else if path.is_file() && crate::util::archive_path::is_supported_archive_path(&path) {
            let parent = path
                .parent()
                .map(PathBuf::from)
                .unwrap_or_else(|| path.clone());
            let parent = crate::infra::fs::normalize_dir_path(parent);
            let target = crate::infra::fs::normalize_dir_path(path);
            self.pending_drop_select = Some(target.clone());
            self.history_back.clear();
            self.history_forward.clear();
            self.scan_after_external_drop(parent, cx);
        } else if let Some(parent) = path.parent() {
            self.pending_drop_select = None;
            let parent = crate::infra::fs::normalize_dir_path(parent.to_path_buf());
            self.history_back.clear();
            self.history_forward.clear();
            self.scan_after_external_drop(parent, cx);
        }
    }

    pub(super) fn has_ready_thumbnail(&self, id: &BookId) -> bool {
        self.thumbnail_store.is_ready_and_not_failed(id)
    }

    pub(super) fn can_start_book(&self, entry: &LibraryEntry) -> bool {
        if self.app_settings.library_view_mode == LibraryViewMode::Details {
            // Details does not queue display thumbnails, so explicit opens must not wait for one.
            return true;
        }
        let requires_ready_thumbnail = matches!(entry, LibraryEntry::Archive(_))
            || (matches!(entry, LibraryEntry::FolderBook(_))
                && self.app_settings.folder_book_open_as_viewer);
        !requires_ready_thumbnail
            || entry
                .thumb_id()
                .is_some_and(|id| self.has_ready_thumbnail(&id))
    }

    pub(super) fn launch_shell_action(
        &mut self,
        action: file_actions::ShellAction,
        path: PathBuf,
        error_context: &'static str,
        cx: &mut Context<Self>,
    ) {
        if matches!(action, file_actions::ShellAction::DefaultApplication) {
            tracing::debug!(path = %path.display(), "video OS open request");
        }
        let path_label = path.display().to_string();
        let result_rx = match file_actions::spawn_shell_action(action, path) {
            Ok(result_rx) => result_rx,
            Err(error) => {
                tracing::warn!(action = error_context, path = %path_label, %error, "failed to start Windows Shell worker");
                return;
            }
        };

        cx.spawn(async move |_, _| {
            let result = result_rx.await.unwrap_or_else(|_| {
                Err(anyhow::anyhow!(
                    "Windows Shell worker ended without a result"
                ))
            });
            if let Err(error) = result {
                tracing::warn!(action = error_context, path = %path_label, %error, "Windows Shell worker failed");
            }
        })
        .detach();
    }

    pub(super) fn launch_viewer_process(
        &mut self,
        launch_args: ViewerProcessLaunch,
        cx: &mut Context<Self>,
    ) {
        self.async_external_action_generation =
            self.async_external_action_generation.wrapping_add(1);
        let generation = self.async_external_action_generation;
        let status_label = format!(
            "{} ({})",
            launch_args.error_context,
            launch_args.status_path.display()
        );
        let ipc_tx = self.ipc_tx.clone();
        let snapshot = self.model.navigation_snapshot.clone();
        let launch =
            cx.background_spawn(
                async move { open_viewer_process_sync(launch_args, ipc_tx, snapshot) },
            );

        cx.spawn(async move |weak, cx| {
            if let Err(error) = launch.await {
                let _ = weak.update(cx, |this, cx| {
                    if this.async_external_action_generation != generation {
                        return;
                    }
                    this.status = format!("{status_label}: {error:#}");
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn start_book(&mut self, entry: LibraryEntry, cx: &mut Context<Self>) {
        self.start_book_impl(entry, false, cx);
    }

    pub(super) fn start_book_by_id(&mut self, id: &BookId, cx: &mut Context<Self>) {
        let Some(entry) = self.model.entry_for_selection(id).cloned() else {
            return;
        };
        self.start_book(entry, cx);
    }

    pub(super) fn start_history_book(&mut self, entry: LibraryEntry, cx: &mut Context<Self>) {
        self.start_book_impl(entry, true, cx);
    }

    pub(super) fn start_book_impl(
        &mut self,
        entry: LibraryEntry,
        from_history: bool,
        cx: &mut Context<Self>,
    ) {
        if !from_history && !self.can_start_book(&entry) {
            return;
        }
        match entry {
            LibraryEntry::Folder(ref folder) => {
                self.navigate_directory(folder.path.to_path_buf(), cx);
                return;
            }
            LibraryEntry::FolderBook(ref folder)
                if !from_history && !self.app_settings.folder_book_open_as_viewer =>
            {
                self.navigate_directory(folder.path.to_path_buf(), cx);
                return;
            }
            LibraryEntry::ImageFile(ref image) => {
                let Some(parent) = image.path.parent() else {
                    self.status = "Image has no parent folder".into();
                    cx.notify();
                    return;
                };
                let start_page = match FolderImageReader::open(parent).and_then(|reader| {
                    reader
                        .page_index_for_path(image.path.as_ref())
                        .ok_or_else(|| anyhow::anyhow!("image not found in folder reader"))
                }) {
                    Ok(page) => page,
                    Err(error) => {
                        self.status = format!("Image folder: {error:#}");
                        cx.notify();
                        return;
                    }
                };
                let image_order_snapshot = self.image_order_snapshot_from_entries(&image.path);
                self.model.record_book_open(image.path.as_ref());
                self.launch_viewer_process(
                    ViewerProcessLaunch {
                        path: parent.to_path_buf(),
                        status_path: image.path.to_path_buf(),
                        start_page: Some(start_page),
                        snapshot_only: true,
                        connect_library: !from_history,
                        ipc_initial_path: Some(parent.to_path_buf()),
                        image_order_snapshot,
                        geometry: self.viewer_launch_geometry,
                        error_context: "Open image viewer",
                        confirm_open: false,
                        resources: self.resources.clone(),
                        app_settings: self.app_settings.clone(),
                        settings_revision: self.settings_revision,
                    },
                    cx,
                );
                return;
            }
            LibraryEntry::VideoFile(ref video) => {
                // Keep Windows file-association behavior without running
                // ShellExecute while this GPUI entity is mutably borrowed.
                self.launch_shell_action(
                    file_actions::ShellAction::DefaultApplication,
                    video.path.to_path_buf(),
                    "Open video",
                    cx,
                );
                return;
            }
            _ => {}
        }
        self.model.record_book_open(entry.path());
        self.launch_viewer_process(
            ViewerProcessLaunch {
                path: entry.path().to_path_buf(),
                status_path: entry.path().to_path_buf(),
                start_page: None,
                snapshot_only: false,
                connect_library: !from_history,
                ipc_initial_path: None,
                image_order_snapshot: None,
                geometry: self.viewer_launch_geometry,
                error_context: "Open viewer",
                confirm_open: false,
                resources: self.resources.clone(),
                app_settings: self.app_settings.clone(),
                settings_revision: self.settings_revision,
            },
            cx,
        );
    }

    pub(super) fn favorite(&mut self, entry: &LibraryEntry, cx: &mut Context<Self>) {
        self.model.toggle_favorite_entry(entry);
        cx.notify();
    }

    pub(super) fn listen_tree_results(&mut self, rx: mpsc::Receiver<()>, cx: &mut Context<Self>) {
        cx.spawn(async move |weak: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut receiver = rx;
            loop {
                let (returned, signal) = cx
                    .background_spawn(async move {
                        let signal = receiver.recv();
                        (receiver, signal)
                    })
                    .await;
                receiver = returned;
                if signal.is_err() {
                    break;
                }
                if weak
                    .update(cx, |this, cx| {
                        let root = this.model.root.clone();
                        if let Some(path) = this.tree.prepare(Some(&root)) {
                            this.navigate_directory(path, cx);
                        } else {
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn unregister_directory(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.has_modal_input_blocker() || window.has_active_dialog(cx) {
            return;
        }
        let mut registrations = self
            .model
            .session
            .favorite_dirs
            .iter()
            .filter(|registration| {
                crate::util::path_eq::paths_equivalent_for_selection(Path::new(registration), path)
            });
        match (registrations.next(), registrations.next()) {
            (Some(registration), None) => {
                self.open_library_confirmation(
                    LibraryConfirmation::UnregisterDirectory(registration.clone()),
                    cx,
                );
            }
            _ => {
                self.status = "Directory registration changed. Reopen the confirmation.".into();
                cx.notify();
            }
        }
    }

    pub(super) fn listen_external_results(
        &mut self,
        rx: mpsc::Receiver<()>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |weak: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut receiver = rx;
            loop {
                let (r, result) = cx
                    .background_spawn(async move {
                        let result = receiver.recv();
                        (receiver, result)
                    })
                    .await;
                receiver = r;
                if result.is_err() {
                    break;
                }
                if weak
                    .update(cx, |this, cx| {
                        while let Some(result) = this.external_worker.try_recv() {
                            this.handle_external_tool_result(result, cx);
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn handle_external_tool_result(
        &mut self,
        result: ExternalToolRunResult,
        cx: &mut Context<Self>,
    ) {
        let Some(running) = self.external_tool_running.as_ref() else {
            tracing::warn!(
                request_id = result.request_id,
                tool = %result.tool_name,
                path = %result.target_path.display(),
                "[external-tool] stale result ignored reason=no-running"
            );
            return;
        };
        if running.request_id != result.request_id
            || running.path != result.target_path
            || running.tool_index != result.tool_index
        {
            tracing::warn!(
                request_id = result.request_id,
                tool = %result.tool_name,
                path = %result.target_path.display(),
                tool_index = result.tool_index,
                running_request_id = running.request_id,
                running_tool = %running.tool_name,
                running_path = %running.path.display(),
                running_tool_index = running.tool_index,
                background = running.background,
                "[external-tool] stale result ignored"
            );
            return;
        }
        let tool_config_changed = running.tool_config_epoch != self.external_tool_config_epoch;
        self.external_tool_running = None;
        if tool_config_changed {
            self.status.clear();
            return;
        }
        let result_is_current_selection = self
            .archive_paths_at_visible_indices(&self.model.effective_selection())
            .iter()
            .any(|path| {
                crate::util::path_eq::paths_equivalent_for_selection(path, &result.target_path)
            });
        if !result_is_current_selection {
            return;
        }
        if !enabled_external_tool_indices(&self.app_settings).contains(&result.tool_index)
            || self.app_settings.external_tools[result.tool_index].name != result.tool_name
        {
            return;
        }
        let until = result
            .success
            .then(|| Instant::now() + Duration::from_secs(3));
        self.external_tool_feedback = Some(ExternalToolFeedback {
            tool_index: result.tool_index,
            path: result.target_path.clone(),
            succeeded: result.success,
            success_until: until,
        });
        if let Some(until) = until {
            let tool_index = result.tool_index;
            let path = result.target_path.clone();
            cx.spawn(async move |weak: WeakEntity<Self>, cx: &mut AsyncApp| {
                cx.background_executor()
                    .timer(until.saturating_duration_since(Instant::now()))
                    .await;
                let _ = weak.update(cx, |this, cx| {
                    if this
                        .external_tool_feedback
                        .as_ref()
                        .is_some_and(|feedback| {
                            feedback.tool_index == tool_index
                                && feedback.path == path
                                && feedback.success_until == Some(until)
                        })
                    {
                        this.external_tool_feedback = None;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        self.status = if result.success && !result.background {
            format!(
                "{} launched (completion is not monitored)",
                result.tool_name
            )
        } else if result.success {
            format!("{} completed ({} ms)", result.tool_name, result.elapsed_ms)
        } else {
            format!(
                "{} failed: {}",
                result.tool_name,
                result.message.as_deref().unwrap_or("unknown error")
            )
        };
    }
}
