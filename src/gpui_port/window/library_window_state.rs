use super::*;
#[derive(Default)]
pub(super) struct LibraryPreviewMachine {
    pub(super) image: Option<(BookId, Arc<RenderImage>)>,
    pub(super) target: Option<BookId>,
    pub(super) hovered: Option<BookId>,
    pub(super) scroll_y: Option<f32>,
    pub(super) hover_generation: u64,
    pub(super) video_generation: u64,
    pub(super) video_tick_pending: bool,
    pub(super) video_decode_in_flight: bool,
    pub(super) video_in_flight_percent: Option<u8>,
    pub(super) video_timeline_start: Option<Instant>,
    pub(super) video_next_scene_sequence: u64,
    pub(super) video_next_scene_due: Option<Instant>,
    pub(super) video_failed: bool,
    pub(super) animated_failed: bool,
    pub(super) animated_scrub_failed: bool,
    pub(super) session: u64,
    pub(super) percent: u8,
    pub(super) video_requested_percent: Option<u8>,
    pub(super) video_displayed_percent: Option<u8>,
    pub(super) static_page: Option<u32>,
    pub(super) static_in_flight_page: Option<u32>,
    pub(super) static_failed: bool,
    pub(super) pointer_scrubbing: bool,
    pub(super) scrub_bucket: Option<u16>,
    pub(super) animated_started: bool,
    pub(super) animated_last_submitted_bucket: Option<u16>,
    pub(super) animated_in_flight_bucket: Option<u16>,
    pub(super) animated_abandon_bucket_mask: u64,
    pub(super) animated_display_bucket: Option<u16>,
    pub(super) animated_last_frame_index: Option<u64>,
    pub(super) animated_decode_in_flight: bool,
    pub(super) animated_unavailable: bool,
    pub(super) pointer_context: Option<PreviewPointerContext>,
    pub(super) window_suspended: bool,
}

#[derive(Clone)]
pub(super) struct VideoPreviewCycleSnapshot {
    pub(super) book_id: BookId,
    pub(super) timeline_start: Instant,
    pub(super) deadline: Instant,
    pub(super) session: u64,
    pub(super) generation: u64,
    pub(super) next_sequence: u64,
}

impl LibraryPreviewMachine {
    pub(super) fn enter_hover(
        &mut self,
        book_id: BookId,
        scroll_y: f32,
        pointer_context: Option<PreviewPointerContext>,
    ) {
        self.hovered = Some(book_id);
        self.scroll_y = Some(scroll_y);
        self.pointer_context = pointer_context;
    }

    pub(super) fn clear_hover(&mut self) {
        self.hovered = None;
        self.hover_generation = self.hover_generation.wrapping_add(1);
    }

    pub(super) fn advance_hover_generation(&mut self) -> u64 {
        self.hover_generation = self.hover_generation.wrapping_add(1);
        self.hover_generation
    }

    pub(super) fn begin_pointer_scrub(&mut self) {
        self.pointer_scrubbing = true;
    }

    pub(super) fn set_pointer_context(&mut self, context: PreviewPointerContext) {
        self.pointer_context = Some(context);
    }

    pub(super) fn set_scroll_position(&mut self, scroll_y: f32) {
        self.scroll_y = Some(scroll_y);
    }

    pub(super) fn video_scrub_requested(&mut self, percent: u8) -> bool {
        self.pointer_scrubbing = true;
        if self.video_failed {
            self.percent = percent;
            self.video_requested_percent = Some(percent);
            return false;
        }
        if self.video_requested_percent == Some(percent) {
            return false;
        }
        self.percent = percent;
        self.video_requested_percent = Some(percent);
        self.video_generation = self.video_generation.wrapping_add(1);
        self.video_tick_pending = false;
        self.video_failed = false;
        !self.video_decode_in_flight
    }

    pub(super) fn leave_video_scrub(&mut self) {
        self.pointer_scrubbing = false;
        self.video_generation = self.video_generation.wrapping_add(1);
        self.video_tick_pending = false;
        self.video_next_scene_due = Some(Instant::now());
    }

    pub(super) fn leave_animated_scrub(&mut self) {
        self.pointer_scrubbing = false;
        self.scrub_bucket = None;
        self.static_page = None;
        self.static_in_flight_page = None;
        self.animated_scrub_failed = false;
        self.animated_last_submitted_bucket = None;
        self.animated_in_flight_bucket = None;
        self.animated_abandon_bucket_mask = 0;
        self.animated_display_bucket = None;
        self.animated_last_frame_index = None;
        self.animated_decode_in_flight = false;
    }

    pub(super) fn begin_animated_auto_resume(&mut self) {
        self.animated_started = true;
    }

    pub(super) fn accept_video_frame(&mut self, percent: u8) {
        self.video_decode_in_flight = false;
        self.video_in_flight_percent = None;
        self.percent = percent;
    }

    pub(super) fn complete_video_frame(&mut self, percent: u8) {
        self.video_displayed_percent = Some(percent);
        self.video_failed = false;
    }

    pub(super) fn fail_video_frame_conversion(&mut self) {
        self.video_failed = true;
        self.video_tick_pending = false;
        self.video_generation = self.video_generation.wrapping_add(1);
    }

    pub(super) fn fail_video_request(&mut self, stop_cycle: bool) {
        self.video_decode_in_flight = false;
        self.video_in_flight_percent = None;
        self.video_tick_pending = false;
        self.video_failed = stop_cycle;
    }

    pub(super) fn clear_animated_abandon_ack(&mut self, mask: u64) {
        self.animated_abandon_bucket_mask &= !mask;
    }

    pub(super) fn complete_animated_frame(&mut self, scrub_bucket: Option<u16>, frame_index: u64) {
        if scrub_bucket.is_some() {
            self.animated_display_bucket = scrub_bucket;
            self.animated_scrub_failed = false;
        } else {
            self.animated_display_bucket = None;
            self.animated_last_frame_index = Some(frame_index);
        }
        self.animated_failed = false;
    }

    pub(super) fn fail_animated_frame(&mut self, scrub_bucket: Option<u16>) {
        if scrub_bucket.is_some() {
            self.animated_scrub_failed = true;
        } else {
            self.animated_started = false;
            self.animated_failed = true;
        }
    }

    pub(super) fn fail_animated_request(&mut self, scrub_bucket: Option<u16>) {
        if scrub_bucket.is_some() {
            self.animated_scrub_failed = true;
        } else {
            self.animated_started = false;
            self.animated_failed = true;
        }
    }

    pub(super) fn mark_animated_unavailable(&mut self) {
        self.animated_started = false;
        self.animated_unavailable = true;
        self.scrub_bucket = None;
        self.animated_failed = false;
        self.animated_scrub_failed = false;
    }

    pub(super) fn finish_static_page(&mut self) {
        self.static_in_flight_page = None;
    }

    pub(super) fn complete_static_page(&mut self) {
        self.static_failed = false;
    }

    pub(super) fn fail_static_page(&mut self) {
        self.static_in_flight_page = None;
        self.static_failed = true;
    }

    pub(super) fn start_session(
        &mut self,
        book_id: BookId,
        scroll_y: f32,
        initial_percent: u8,
        video: bool,
        pointer_scrubbing: bool,
    ) -> u64 {
        self.session = self.session.wrapping_add(1);
        self.video_generation = self.video_generation.wrapping_add(1);
        self.video_tick_pending = false;
        self.video_failed = false;
        self.target = Some(book_id);
        self.scroll_y = Some(scroll_y);
        self.video_decode_in_flight = false;
        self.video_in_flight_percent = None;
        self.video_timeline_start = None;
        self.video_next_scene_sequence = 0;
        self.video_next_scene_due = None;
        self.percent = initial_percent;
        self.video_requested_percent = video.then_some(initial_percent);
        self.video_displayed_percent = None;
        self.static_page = None;
        self.static_in_flight_page = None;
        self.static_failed = false;
        self.pointer_scrubbing = pointer_scrubbing;
        self.scrub_bucket = None;
        self.animated_started = false;
        self.animated_last_submitted_bucket = None;
        self.animated_in_flight_bucket = None;
        self.animated_abandon_bucket_mask = 0;
        self.animated_display_bucket = None;
        self.animated_last_frame_index = None;
        self.animated_decode_in_flight = false;
        self.animated_failed = false;
        self.animated_scrub_failed = false;
        self.animated_unavailable = false;
        self.session
    }

    pub(super) fn start_video_request(&mut self, timeline_start: Instant) {
        self.video_timeline_start = Some(timeline_start);
        self.video_next_scene_sequence = 1;
        self.video_next_scene_due = Some(timeline_start + VIDEO_PREVIEW_INTERVAL);
        self.video_decode_in_flight = true;
        self.video_in_flight_percent = Some(self.percent);
    }

    pub(super) fn video_cycle_candidate(&self) -> Option<VideoPreviewCycleSnapshot> {
        if self.video_tick_pending || self.video_decode_in_flight || self.video_failed {
            return None;
        }
        Some(VideoPreviewCycleSnapshot {
            book_id: self.target.clone()?,
            timeline_start: self.video_timeline_start?,
            deadline: self.video_next_scene_due.unwrap_or_else(Instant::now),
            session: self.session,
            generation: self.video_generation,
            next_sequence: self.video_next_scene_sequence,
        })
    }

    pub(super) fn begin_video_cycle(&mut self, cycle: &VideoPreviewCycleSnapshot) -> bool {
        if self.video_tick_pending
            || self.video_decode_in_flight
            || self.video_failed
            || self.session != cycle.session
            || self.video_generation != cycle.generation
            || self.target.as_ref() != Some(&cycle.book_id)
            || self.video_timeline_start != Some(cycle.timeline_start)
        {
            return false;
        }
        self.video_tick_pending = true;
        true
    }

    pub(super) fn complete_video_cycle_tick(
        &mut self,
        cycle: &VideoPreviewCycleSnapshot,
        now: Instant,
    ) -> Option<u8> {
        if !self.video_tick_pending
            || self.session != cycle.session
            || self.video_generation != cycle.generation
            || self.target.as_ref() != Some(&cycle.book_id)
            || self.pointer_scrubbing
        {
            return None;
        }
        self.video_tick_pending = false;
        let timeline_sequence =
            now.saturating_duration_since(cycle.timeline_start)
                .as_secs_f64()
                .div_euclid(VIDEO_PREVIEW_INTERVAL.as_secs_f64()) as u64;
        let sequence = cycle.next_sequence.max(timeline_sequence);
        let scene = sequence % u64::from(VIDEO_PREVIEW_SCENE_COUNT);
        let scene_percent = VIDEO_PREVIEW_FIRST_SCENE_PERCENT
            .saturating_add((scene as u8).saturating_mul(VIDEO_PREVIEW_STEP_PERCENT));
        let following_sequence = sequence.saturating_add(1);
        self.percent = scene_percent;
        self.video_requested_percent = Some(scene_percent);
        self.video_next_scene_sequence = following_sequence;
        self.video_next_scene_due =
            Some(cycle.timeline_start + VIDEO_PREVIEW_INTERVAL.mul_f64(following_sequence as f64));
        Some(scene_percent)
    }

    pub(super) fn begin_video_scene_request(&mut self, scene_percent: u8) -> bool {
        if self.video_decode_in_flight {
            return false;
        }
        self.percent = scene_percent;
        self.video_requested_percent = Some(scene_percent);
        self.video_decode_in_flight = true;
        self.video_in_flight_percent = Some(scene_percent);
        true
    }

    pub(super) fn replace_image(
        &mut self,
        book_id: BookId,
        image: Arc<RenderImage>,
    ) -> Option<Arc<RenderImage>> {
        self.image
            .replace((book_id, image))
            .map(|(_, replaced)| replaced)
    }

    pub(super) fn take_image(&mut self) -> Option<Arc<RenderImage>> {
        self.image.take().map(|(_, image)| image)
    }

    pub(super) fn start_animated_request(&mut self, scrub_bucket: Option<u16>) {
        self.pointer_scrubbing = scrub_bucket.is_some();
        self.scrub_bucket = scrub_bucket;
        self.animated_started = true;
        self.animated_last_submitted_bucket = scrub_bucket;
        self.animated_in_flight_bucket = scrub_bucket;
        self.animated_decode_in_flight = scrub_bucket.is_some();
    }

    pub(super) fn start_static_request(&mut self, page_index: u32) {
        self.static_page = Some(page_index);
        self.static_in_flight_page = Some(page_index);
        self.pointer_scrubbing = true;
    }

    pub(super) fn prepare_static_page_request(
        &mut self,
        page_index: u32,
        page_count: usize,
    ) -> bool {
        if self.static_page == Some(page_index) {
            return false;
        }
        self.static_failed = false;
        page_count >= 2
    }

    pub(super) fn prepare_animated_scrub(&mut self, bucket: u16) -> bool {
        if self.animated_unavailable {
            return false;
        }
        if self.scrub_bucket != Some(bucket) {
            self.animated_scrub_failed = false;
        }
        !self.animated_scrub_failed
    }

    pub(super) fn begin_animated_scrub(
        &mut self,
        bucket: u16,
    ) -> Option<AnimatedPreviewScrubTransition> {
        self.scrub_bucket = Some(bucket);
        if self.animated_started {
            if self.animated_display_bucket == Some(bucket) {
                let request_bucket = self
                    .animated_in_flight_bucket
                    .or(self.animated_last_submitted_bucket)
                    .unwrap_or(bucket);
                if self.animated_decode_in_flight {
                    self.animated_abandon_bucket_mask |=
                        1u64.checked_shl(u32::from(request_bucket)).unwrap_or(0);
                }
                return Some(AnimatedPreviewScrubTransition::Cancel {
                    request_bucket,
                    abandon_mask: self.animated_abandon_bucket_mask,
                    decode_in_flight: self.animated_decode_in_flight,
                });
            }
            if self.animated_in_flight_bucket == Some(bucket)
                || self.animated_last_submitted_bucket == Some(bucket)
            {
                return None;
            }
            if self.animated_decode_in_flight
                && self
                    .animated_in_flight_bucket
                    .is_some_and(|in_flight| in_flight != bucket)
            {
                let in_flight = self.animated_in_flight_bucket.unwrap();
                self.animated_abandon_bucket_mask |=
                    1u64.checked_shl(u32::from(in_flight)).unwrap_or(0);
            }
            self.animated_decode_in_flight = true;
            self.animated_last_submitted_bucket = Some(bucket);
            self.animated_in_flight_bucket = Some(bucket);
            Some(AnimatedPreviewScrubTransition::Request {
                bucket,
                abandon_mask: self.animated_abandon_bucket_mask,
                start_worker: false,
            })
        } else {
            self.animated_started = true;
            self.animated_decode_in_flight = true;
            self.animated_last_submitted_bucket = Some(bucket);
            self.animated_in_flight_bucket = Some(bucket);
            Some(AnimatedPreviewScrubTransition::Request {
                bucket,
                abandon_mask: self.animated_abandon_bucket_mask,
                start_worker: true,
            })
        }
    }

    pub(super) fn animated_scrub_cancelled(&mut self, decode_in_flight: bool) {
        if decode_in_flight {
            self.animated_decode_in_flight = false;
            self.animated_in_flight_bucket = None;
            self.animated_last_submitted_bucket = None;
        }
    }

    pub(super) fn stop(&mut self) {
        self.target = None;
        self.scroll_y = None;
        self.video_requested_percent = None;
        self.video_displayed_percent = None;
        self.reset_static_request();
        self.pointer_scrubbing = false;
        self.scrub_bucket = None;
        self.animated_started = false;
        self.animated_last_submitted_bucket = None;
        self.animated_in_flight_bucket = None;
        self.animated_abandon_bucket_mask = 0;
        self.animated_display_bucket = None;
        self.animated_last_frame_index = None;
        self.animated_decode_in_flight = false;
        self.animated_failed = false;
        self.animated_scrub_failed = false;
        self.animated_unavailable = false;
        self.video_generation = self.video_generation.wrapping_add(1);
        self.video_tick_pending = false;
        self.reset_video_request();
        self.video_timeline_start = None;
        self.video_next_scene_sequence = 0;
        self.video_next_scene_due = None;
        self.video_failed = false;
        self.hovered = None;
        self.pointer_context = None;
        self.hover_generation = self.hover_generation.wrapping_add(1);
    }

    pub(super) fn clear_animated_request_if_matches(&mut self, scrub_bucket: Option<u16>) {
        if self.animated_in_flight_bucket == scrub_bucket {
            self.animated_decode_in_flight = false;
            self.animated_in_flight_bucket = None;
        }
        if self.animated_last_submitted_bucket == scrub_bucket {
            self.animated_last_submitted_bucket = None;
        }
    }

    pub(super) fn reset_static_request(&mut self) {
        self.static_page = None;
        self.static_in_flight_page = None;
        self.static_failed = false;
    }

    pub(super) fn reset_video_request(&mut self) {
        self.video_requested_percent = None;
        self.video_displayed_percent = None;
        self.video_in_flight_percent = None;
        self.video_decode_in_flight = false;
    }
}

pub(super) enum AnimatedPreviewScrubTransition {
    Cancel {
        request_bucket: u16,
        abandon_mask: u64,
        decode_in_flight: bool,
    },
    Request {
        bucket: u16,
        abandon_mask: u64,
        start_worker: bool,
    },
}

pub struct LibraryWindow {
    #[cfg(windows)]
    pub(super) native_titlebar_colors: Option<(u32, u32)>,
    pub(super) window_handle: AnyWindowHandle,
    pub(super) model: LibraryModel,
    pub(super) startup_outer_rect: Option<[f32; 4]>,
    pub(super) startup_outer_rect_adjustment_attempts: u8,
    pub(super) startup_outer_rect_retry_scheduled: bool,
    pub(super) startup_outer_rect_restore_failed: bool,
    pub(super) startup_outer_rect_failure_bounds: Option<[f32; 4]>,
    pub(super) tree: FolderTreeState,
    pub(super) tree_entity: Entity<library_tree::LibraryTree>,
    pub(super) tree_entity_subscription: Option<Subscription>,
    pub(super) history_entity: Entity<library_history_entity::LibraryHistory>,
    pub(super) history_entity_subscription: Option<Subscription>,
    pub(super) history_entity_notify_observer: Option<Subscription>,
    pub(super) tree_rows_snapshot: Arc<Vec<TreeRow>>,
    pub(super) tree_rows_snapshot_revision: u64,
    pub(super) grid_entity: Entity<library_grid_entity::LibraryGrid>,
    pub(super) grid_entity_subscription: Option<Subscription>,
    pub(super) grid_input_signature: Option<u64>,
    pub(super) grid_input_snapshot: Option<library_grid_entity::LibraryGridInput>,
    pub(super) filter_entity: Entity<library_filter::LibraryFilter>,
    pub(super) filter_entity_subscription: Option<Subscription>,
    pub(super) toolbar_entity: Entity<library_toolbar::LibraryToolbar>,
    pub(super) toolbar_entity_subscription: Option<Subscription>,
    pub(super) directory_watcher: LibraryChangeWatcher,
    pub(super) ipc_tx: mpsc::Sender<LibraryIpcRequest>,
    pub(super) app_settings: AppSettings,
    pub(super) viewer_launch_geometry: ViewerLaunchGeometry,
    pub(super) resources: PerformanceResources,
    pub(super) search: Entity<InputState>,
    pub(super) pending_search_input_value: Option<String>,
    pub(super) search_placeholder: String,
    pub(super) directory_input: Entity<InputState>,
    pub(super) last_synced_directory: String,
    pub(super) clear_path_input_pending: bool,
    pub(super) path_editing: bool,
    pub(super) pending_scan_restore: Option<(u64, LibraryNavigationEntry)>,
    pub(super) pending_drop_select: Option<PathBuf>,
    pub(super) pending_manual_reload_restore: Option<(u64, Option<PathBuf>, f32)>,
    pub(super) pending_navigation_selection: Option<PathBuf>,
    pub(super) pending_path_input_selection: Option<(u64, PathBuf)>,
    pub(super) _search_subscription: gpui_kit::Subscription,
    pub(super) _directory_subscription: gpui_kit::Subscription,
    pub(super) _left_pane_subscription: Subscription,
    pub(super) presentation_update_subscription: Option<Subscription>,
    pub(super) presentation_bounds_subscription: Option<Subscription>,
    pub(super) presentation_snapshot: Option<library_render::LibraryPresentationSnapshot>,
    pub(super) left_pane_resize: Entity<ResizableState>,
    pub(super) tabs: Entity<LibraryTabs>,
    pub(super) dialogs: Entity<library_dialogs::LibraryDialogs>,
    pub(super) dialogs_subscription: Option<Subscription>,
    pub(super) divider_click_start: DividerClickStart,
    pub(super) focus: FocusHandle,
    pub(super) confirmation_focus_scope: FocusHandle,
    pub(super) confirmation_action_focus: FocusHandle,
    pub(super) confirmation_cancel_focus: FocusHandle,
    pub(super) confirmation_close_focus: FocusHandle,
    pub(super) about_dialog_open: bool,
    pub(super) about_focus_scope: FocusHandle,
    pub(super) about_title_close_focus: FocusHandle,
    pub(super) about_github_focus: FocusHandle,
    pub(super) about_latest_focus: FocusHandle,
    pub(super) about_close_focus: FocusHandle,
    pub(super) thumbnail_store: LibraryThumbnailStore,
    pub(super) added_history_store: AddedHistoryStore,
    pub(super) added_history_entries: Vec<HistoryEntry>,
    pub(super) added_history_revision: u64,
    pub(super) loaded_added_history_revision: Option<u64>,
    pub(super) added_history_save_running: bool,
    pub(super) added_history_save_failed: bool,
    pub(super) added_history_failed_stamp:
        Option<crate::infra::added_history_store::AddedHistoryFileStampState>,
    pub(super) close_after_added_history_save: bool,
    pub(super) history_list_cache: Option<HistoryListCache>,
    pub(super) history_reconcile_scheduled: bool,
    pub(super) history_reconcile_generation: u64,
    pub(super) history_cache_revision: u64,
    pub(super) history_viewport_height: Option<f32>,
    pub(super) history_theme_revision: u64,
    pub(super) history_demand_key: Option<HistoryDemandKey>,
    pub(super) history_work_path_index: HashMap<String, usize>,
    pub(super) history_work_path_revision: Option<u64>,
    pub(super) selected_archive_paths_cache:
        Option<(SelectedArchivePathsCacheKey, Arc<Vec<PathBuf>>)>,
    pub(super) preview: LibraryPreviewMachine,
    pub(super) thumb_worker: Arc<ThumbWorker>,
    pub(super) thumb_disk_cache: Option<Arc<DiskCache>>,
    pub(super) external_worker: Arc<ExternalToolWorker>,
    pub(super) artifact_gate: Arc<RwLock<()>>,
    pub(super) artifact_failure_cache: Option<ArtifactFailureDiskCache>,
    pub(super) page_map_failure_cache: HashMap<BookId, (SourceRevision, bool)>,
    pub(super) page_map_failure_revision: u64,
    pub(super) external_tool_running: Option<ExternalToolRunning>,
    pub(super) external_tool_feedback: Option<ExternalToolFeedback>,
    pub(super) external_tool_config_epoch: u64,
    pub(super) external_request_id: u64,
    pub(super) filename_token_selection: HashMap<PathBuf, usize>,
    pub(super) settings_revision: Option<(SystemTime, u64)>,
    pub(super) scan_generation: u64,
    pub(super) async_load_generation: u64,
    pub(super) diff_scan_generation: u64,
    pub(super) async_load_running: bool,
    pub(super) diff_scan_running: bool,
    pub(super) pending_source_changed_refresh: Option<PathBuf>,
    pub(super) kind_config_last_modified: Option<SystemTime>,
    pub(super) async_external_action_generation: u64,
    pub(super) status: String,
    pub(super) observed_status: String,
    pub(super) status_notification_task: Option<gpui_kit::Task<()>>,
    pub(super) pending_confirmation: Option<LibraryConfirmation>,
    pub(super) confirmation_choice: LibraryConfirmationChoice,
    pub(super) confirmation_keys: crate::gpui_port::components::DialogKeyCapture,
    pub(super) _window_activation: Subscription,
    pub(super) _window_visibility: Subscription,
    pub(in crate::gpui_port) settings_panel:
        Option<Entity<crate::gpui_port::settings_window::SettingsWindow>>,
    pub(super) pending_settings_panel_reload: Option<AppSettings>,
    pub(super) rename_dialog: Option<Entity<RenameWindow>>,
    pub(super) properties_dialog: Option<Entity<PropertiesWindow>>,
    pub(super) group_dialog: Option<Entity<GroupDialogWindow>>,
    // This is a viewport property, not a hard-coded file limit.
    pub(super) columns: usize,
    pub(super) grid_available_width: f32,
    pub(super) grid_scrollbar_visible: bool,
    pub(super) grid_viewport_height: Option<f32>,
    pub(super) grid_geometry: Option<LibraryGridGeometry>,
    pub(super) scroll_primary_into_view_pending: bool,
    pub(super) ctrl_wheel_delta: i8,
    pub(super) ctrl_wheel_pointer: Option<(f32, f32)>,
    pub(super) grid_scroll: VirtualListScrollHandle,
    pub(super) grid_row_sizes: Option<(LibraryGridRowSizesKey, LibraryGridRowSizes)>,
    pub(super) filter_scroll_restore_y: Option<(PathBuf, f32)>,
    pub(super) visible_artifact_reconcile_scheduled: bool,
    pub(super) visible_artifact_reconcile_generation: u64,
    pub(super) visible_artifact_demand_key: Option<VisibleArtifactDemandKey>,
    pub(super) left_pane_scroll: VirtualListScrollHandle,
    pub(super) history_scroll: VirtualListScrollHandle,
    pub(super) tree_scroll: VirtualListScrollHandle,
    pub(super) history_back: Vec<LibraryNavigationEntry>,
    pub(super) history_forward: Vec<LibraryNavigationEntry>,
}
