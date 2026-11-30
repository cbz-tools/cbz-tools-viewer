use super::*;

impl ViewerWindow {
    fn remember_book_navigation_response(&mut self, response: BookNavigationResponse) {
        if response.navigation_generation != self.navigation_generation {
            return;
        }
        let replaces_current = self
            .last_navigation_response
            .as_ref()
            .is_none_or(|current| response.request_id >= current.request_id);
        if replaces_current {
            self.last_navigation_response = Some(response);
        }
    }

    fn resync_book_navigation_to_last_response(
        &mut self,
        request_id: u64,
        forward: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(response) = self.last_navigation_response.clone().filter(|response| {
            response.navigation_generation == self.navigation_generation
                && response.request_id < request_id
        }) else {
            return false;
        };
        if self.document.as_ref().is_some_and(|document| {
            crate::util::path_eq::paths_equivalent_for_selection(&response.path, &document.path)
        }) {
            return false;
        }

        self.notify_reading_session();
        self.set_current_favorite_state_for_path(
            &response.path,
            response.book_state.favorite_state,
        );
        self.initial_book_state = None;
        let open_attempt_id = self.reserve_open_attempt_id();
        self.open_navigation_target(
            NavigationOpenContext {
                request_id,
                target_request_id: response.request_id,
                open_attempt_id,
                direction: if forward { "forward" } else { "backward" },
                source_generation: response.source_generation,
                navigation_generation: response.navigation_generation,
                path: response.path,
                book_state: response.book_state,
                is_resync: true,
            },
            cx,
        );
        true
    }

    fn response_matches_request(
        &self,
        request_kind: &PendingViewerRequest,
        event: &LibraryToViewer,
    ) -> bool {
        match (request_kind, event) {
            (
                PendingViewerRequest::ViewerState { path, generation },
                LibraryToViewer::ResponseViewerState { .. },
            ) => {
                *generation == self.open_generation
                    && crate::util::path_eq::paths_equivalent_for_selection(path, &self.source)
            }
            (
                PendingViewerRequest::Favorite {
                    path, generation, ..
                },
                LibraryToViewer::FavoriteToggleResponse { .. },
            ) => {
                (crate::util::path_eq::paths_equivalent_for_selection(path, &self.source)
                    && (*generation == self.open_generation
                        || self
                            .favorite_state_path
                            .as_ref()
                            .is_some_and(|active_path| {
                                crate::util::path_eq::paths_equivalent_for_selection(
                                    active_path,
                                    path,
                                )
                            })))
                    || self.retained_book_display.as_ref().is_some_and(|snapshot| {
                        crate::util::path_eq::paths_equivalent_for_selection(path, &snapshot.source)
                    })
            }
            (PendingViewerRequest::FilterState, LibraryToViewer::FilterStateResponse { .. })
            | (PendingViewerRequest::ApplyFilter, LibraryToViewer::ApplyFilterTokenAck { .. })
            | (PendingViewerRequest::ClearFilter, LibraryToViewer::ClearFilterAck { .. }) => true,
            (
                PendingViewerRequest::ReadingSession { generation },
                LibraryToViewer::ReadingSessionFinishedAck { .. },
            ) => *generation == self.open_generation,
            (
                PendingViewerRequest::Navigation {
                    navigation_generation,
                    ..
                },
                LibraryToViewer::NavigateTo { .. } | LibraryToViewer::NoMoreBooks { .. },
            ) => *navigation_generation == self.navigation_generation,
            (
                PendingViewerRequest::DeleteBook {
                    source, generation, ..
                },
                LibraryToViewer::Deleted { .. },
            )
            | (
                PendingViewerRequest::RebuildPages { source, generation },
                LibraryToViewer::NavigateTo { .. } | LibraryToViewer::NoMoreBooks { .. },
            ) => {
                *generation == self.open_generation
                    && crate::util::path_eq::paths_equivalent_for_selection(source, &self.source)
            }
            (
                PendingViewerRequest::DeleteDialogProbe { source, generation },
                LibraryToViewer::AdjacentBooks {
                    kind: AdjacentBooksKind::DeleteDialog,
                    ..
                },
            ) => {
                *generation == self.open_generation
                    && crate::util::path_eq::paths_equivalent_for_selection(source, &self.source)
            }
            (
                PendingViewerRequest::Adjacent {
                    kind: expected,
                    source,
                    generation,
                },
                LibraryToViewer::AdjacentBooks { kind, .. },
            ) => {
                expected == kind
                    && *generation == self.open_generation
                    && crate::util::path_eq::paths_equivalent_for_selection(source, &self.source)
            }
            (
                PendingViewerRequest::ViewerState { path, generation },
                LibraryToViewer::Error { .. },
            ) => {
                *generation == self.open_generation
                    && crate::util::path_eq::paths_equivalent_for_selection(path, &self.source)
            }
            (
                PendingViewerRequest::Favorite {
                    path, generation, ..
                },
                LibraryToViewer::Error { .. },
            ) => {
                (crate::util::path_eq::paths_equivalent_for_selection(path, &self.source)
                    && (*generation == self.open_generation
                        || self
                            .favorite_state_path
                            .as_ref()
                            .is_some_and(|active_path| {
                                crate::util::path_eq::paths_equivalent_for_selection(
                                    active_path,
                                    path,
                                )
                            })))
                    || self.retained_book_display.as_ref().is_some_and(|snapshot| {
                        crate::util::path_eq::paths_equivalent_for_selection(path, &snapshot.source)
                    })
            }
            (
                PendingViewerRequest::Navigation {
                    navigation_generation,
                    ..
                },
                LibraryToViewer::Error { .. },
            ) => *navigation_generation == self.navigation_generation,
            (
                PendingViewerRequest::DeleteBook {
                    source, generation, ..
                },
                LibraryToViewer::Error { .. },
            )
            | (
                PendingViewerRequest::RebuildPages { source, generation },
                LibraryToViewer::Error { .. },
            )
            | (
                PendingViewerRequest::DeleteDialogProbe { source, generation },
                LibraryToViewer::Error { .. },
            ) => {
                *generation == self.open_generation
                    && crate::util::path_eq::paths_equivalent_for_selection(source, &self.source)
            }
            (
                PendingViewerRequest::Adjacent {
                    source, generation, ..
                },
                LibraryToViewer::Error { .. },
            ) => {
                *generation == self.open_generation
                    && crate::util::path_eq::paths_equivalent_for_selection(source, &self.source)
            }
            (PendingViewerRequest::FilterState, LibraryToViewer::Error { .. }) => true,
            _ => false,
        }
    }
    fn dispatch_ipc_reply(
        &mut self,
        event: LibraryToViewer,
        request_kind: PendingViewerRequest,
        request_id: u64,
        cx: &mut Context<Self>,
    ) {
        match event {
            LibraryToViewer::NavigateTo {
                path, book_state, ..
            } => {
                self.handle_navigation_target_reply(request_id, path, book_state, request_kind, cx)
            }
            LibraryToViewer::NoMoreBooks { .. } => {
                self.handle_no_more_books_reply(request_id, request_kind, cx)
            }
            LibraryToViewer::AdjacentBooks {
                request_id,
                prev,
                next,
                kind,
            } => self.handle_adjacent_books_reply(request_id, prev, next, kind, request_kind, cx),
            LibraryToViewer::ResponseViewerState {
                book_state,
                image_order_snapshot,
                ..
            } => {
                if let PendingViewerRequest::ViewerState { path, .. } = &request_kind {
                    self.set_current_favorite_state_for_path(path, book_state.favorite_state);
                }
                let snapshot_applied = self.snapshot_only
                    && image_order_snapshot
                        .as_ref()
                        .is_some_and(|snapshot| self.apply_image_order_snapshot(snapshot, cx));
                if snapshot_applied {
                    cx.notify();
                    return;
                }
                if self.document.is_none() {
                    self.initial_book_state = Some(book_state);
                } else {
                    let start_page = book_state.start_page;
                    let mut requeue_start_page = false;
                    if let Some(page) = start_page
                        && self.launch_start_page.is_none()
                        && self
                            .document
                            .as_ref()
                            .is_some_and(ViewerDocument::initial_load_pending)
                        && let Some(document) = self.document.as_mut()
                    {
                        requeue_start_page =
                            document.apply_start_page_before_initial_load(Some(page as u32));
                    }
                    if requeue_start_page {
                        self.enqueue_document_visible_and_neighbors(cx);
                    }
                }
                cx.notify();
            }
            LibraryToViewer::FavoriteToggleResponse { favorite_state, .. } => {
                if let PendingViewerRequest::Favorite { path, .. } = &request_kind {
                    self.set_favorite_state_for_path(path, favorite_state);
                }
                cx.notify();
            }
            LibraryToViewer::ApplyFilterTokenAck { .. } => {
                self.request_filter_state(cx);
            }
            LibraryToViewer::ClearFilterAck { .. } => {
                self.request_filter_state(cx);
            }
            LibraryToViewer::FilterStateResponse { active, .. } => {
                self.filter_active = Some(active);
                self.refresh_filter_context_menu(cx);
                cx.notify();
            }
            LibraryToViewer::ReadingSessionFinishedAck { request_id } => {
                if let Some(document) = self.document.as_mut() {
                    document.complete_reading_session_notification();
                }
                if self.close_after_reading_session == Some(request_id) {
                    self.close_after_reading_session = None;
                    let handle = self.window_handle;
                    let _ = cx.update_window(handle, |_, window, app| {
                        crate::platform::close_window(window, app)
                    });
                }
            }
            LibraryToViewer::Deleted {
                next_path,
                next_book_state,
                spad_targets,
                ..
            } => {
                let delete_and_next = matches!(
                    &request_kind,
                    PendingViewerRequest::DeleteBook {
                        next_book: true,
                        ..
                    }
                );
                if delete_and_next {
                    if let (Some(path), Some(book_state)) = (next_path, next_book_state) {
                        let _ = self.notify_reading_session();
                        self.set_current_favorite_state_for_path(&path, book_state.favorite_state);
                        self.pending_delete_spad_targets = spad_targets.map(|targets| *targets);
                        self.open_with_options(
                            path,
                            book_state.start_page.map(|page| page as u32),
                            false,
                            cx,
                        );
                    } else if !self.begin_reading_session_close_wait(cx) {
                        let handle = self.window_handle;
                        let _ = cx.update_window(handle, |_, window, app| {
                            crate::platform::close_window(window, app)
                        });
                    }
                } else if self.begin_reading_session_close_wait(cx) {
                    cx.notify();
                } else {
                    let handle = self.window_handle;
                    let _ = cx.update_window(handle, |_, window, app| {
                        crate::platform::close_window(window, app)
                    });
                }
            }
            LibraryToViewer::Error {
                request_id,
                code,
                retryable,
            } => {
                tracing::warn!(request_id, code = ?code, retryable, "viewer.ipc.response.error");
                match request_kind {
                    PendingViewerRequest::RebuildPages { .. } => {
                        if retryable && self.retry_page_range_delete(cx) {
                            cx.notify();
                        } else {
                            self.page_range_rebuild_in_flight = false;
                            self.page_range_retry_budget = 0;
                            self.page_range_delete_error = Some(
                                tr(self.app_settings.ui_language, TextKey::DeleteRangeFailed)
                                    .to_owned(),
                            );
                            cx.notify();
                        }
                    }
                    PendingViewerRequest::DeleteBook { .. } => {
                        self.show_error_feedback(
                            tr(self.app_settings.ui_language, TextKey::DeleteFailed),
                            cx,
                        );
                        if self.document.is_none() && self.source.exists() {
                            let path = self.source.clone();
                            self.open(path, cx);
                        } else {
                            cx.notify();
                        }
                    }
                    PendingViewerRequest::Favorite { path, previous, .. } => {
                        self.set_favorite_state_for_path(&path, previous);
                        self.show_error_feedback(
                            tr(self.app_settings.ui_language, TextKey::FavoriteUpdateFailed),
                            cx,
                        );
                    }
                    PendingViewerRequest::FilterState => {
                        self.filter_active = None;
                        self.refresh_filter_context_menu(cx);
                        cx.notify();
                    }
                    PendingViewerRequest::Navigation { .. } => {
                        if self.latest_navigation_request == Some(request_id) {
                            self.latest_navigation_request = None;
                        }
                        self.show_error_feedback(format!("Library request failed: {code:?}"), cx);
                        cx.notify();
                    }
                    PendingViewerRequest::Adjacent {
                        kind: AdjacentBooksKind::BoundaryPreview,
                        ..
                    } => {
                        if self.document.as_mut().is_some_and(|document| {
                            document.boundary_preview_clear_if_matches(request_id)
                        }) {
                            self.clear_boundary_preview_render_state();
                            cx.notify();
                        }
                    }
                    PendingViewerRequest::Adjacent { .. } => {}
                    PendingViewerRequest::DeleteDialogProbe { .. } => {
                        self.delete_book_dialog_pending = false;
                        self.show_error_feedback(
                            "Deleting a book requires a connected Library",
                            cx,
                        );
                    }
                    _ => {
                        self.show_error_feedback(format!("Library request failed: {code:?}"), cx);
                        if self.document.is_none() && self.source.exists() {
                            let path = self.source.clone();
                            self.open(path, cx);
                        } else {
                            cx.notify();
                        }
                    }
                }
            }
        }
    }
    fn handle_navigation_target_reply(
        &mut self,
        request_id: u64,
        path: PathBuf,
        book_state: ViewerBookState,
        request_kind: PendingViewerRequest,
        cx: &mut Context<Self>,
    ) {
        if matches!(&request_kind, PendingViewerRequest::RebuildPages { .. }) {
            self.clear_delete_range(cx);
            self.discard_reading_session_notification();
        }
        if matches!(&request_kind, PendingViewerRequest::Navigation { .. }) {
            let _ = self.notify_reading_session();
        }
        self.set_current_favorite_state_for_path(&path, book_state.favorite_state);
        self.initial_book_state = None;
        if let PendingViewerRequest::Navigation {
            open_attempt_id,
            source_generation,
            navigation_generation,
            forward,
            ..
        } = request_kind
        {
            self.open_navigation_target(
                NavigationOpenContext {
                    request_id,
                    target_request_id: request_id,
                    open_attempt_id,
                    direction: if forward { "forward" } else { "backward" },
                    source_generation,
                    navigation_generation,
                    path,
                    book_state,
                    is_resync: false,
                },
                cx,
            );
        } else {
            self.open_with_options(
                path,
                book_state.start_page.map(|page| page as u32),
                false,
                cx,
            );
        }
    }

    fn handle_no_more_books_reply(
        &mut self,
        request_id: u64,
        request_kind: PendingViewerRequest,
        cx: &mut Context<Self>,
    ) {
        let rebuilding_pages = matches!(&request_kind, PendingViewerRequest::RebuildPages { .. });
        let resynced = if let PendingViewerRequest::Navigation { forward, .. } = &request_kind {
            self.show_error_feedback(
                tr(
                    self.app_settings.ui_language,
                    if *forward {
                        TextKey::NoNextBook
                    } else {
                        TextKey::NoPreviousBook
                    },
                ),
                cx,
            );
            self.resync_book_navigation_to_last_response(request_id, *forward, cx)
        } else {
            false
        };
        if !resynced && self.latest_navigation_request == Some(request_id) {
            self.latest_navigation_request = None;
        }
        if rebuilding_pages {
            self.clear_delete_range(cx);
            self.discard_reading_session_notification();
        }
        if rebuilding_pages || (self.document.is_none() && !resynced) {
            let handle = self.window_handle;
            let _ = cx.update_window(handle, |_, window, app| {
                crate::platform::close_window(window, app)
            });
        }
    }

    fn handle_adjacent_books_reply(
        &mut self,
        request_id: u64,
        prev: Option<AdjacentBook>,
        next: Option<AdjacentBook>,
        kind: AdjacentBooksKind,
        request_kind: PendingViewerRequest,
        cx: &mut Context<Self>,
    ) {
        if kind == AdjacentBooksKind::Spad {
            let prev_layout_settings = prev
                .as_ref()
                .map(|book| self.adjacent_spad_layout_settings(book));
            let next_layout_settings = next
                .as_ref()
                .map(|book| self.adjacent_spad_layout_settings(book));
            self.adjacent_prev_path = prev.as_ref().map(|book| book.path.clone());
            self.adjacent_next_path = next.as_ref().map(|book| book.path.clone());
            if let Some(doc) = self.document.as_mut() {
                doc.configure_spad_targets(
                    prev,
                    next,
                    prev_layout_settings,
                    next_layout_settings,
                    None,
                );
            }
        } else if kind == AdjacentBooksKind::BoundaryPreview {
            let direction = self
                .document
                .as_ref()
                .and_then(|document| document.boundary_preview_direction_for_request(request_id));
            if let Some(direction) = direction {
                let candidate = match direction {
                    BoundaryPreviewDirection::Previous => prev,
                    BoundaryPreviewDirection::Next => next,
                };
                if let Some(book) = candidate {
                    let accepted = self.document.as_mut().is_some_and(|document| {
                        document
                            .boundary_preview_mark_ready_for_path(request_id, book.path.as_path())
                    });
                    if accepted {
                        self.load_boundary_preview_thumbnail(request_id, book.path, cx);
                    } else if self.document.as_mut().is_some_and(|document| {
                        document.boundary_preview_clear_if_matches(request_id)
                    }) {
                        self.clear_boundary_preview_render_state();
                        cx.notify();
                    }
                } else if self
                    .document
                    .as_mut()
                    .is_some_and(|document| document.boundary_preview_clear_if_matches(request_id))
                {
                    self.clear_boundary_preview_render_state();
                    cx.notify();
                }
            }
        } else if kind == AdjacentBooksKind::DeleteDialog
            && matches!(
                &request_kind,
                PendingViewerRequest::DeleteDialogProbe { .. }
            )
        {
            self.delete_book_dialog_pending = false;
            self.delete_book_choice = ViewerDeleteChoice::DeleteAndNext;
            self.delete_book_dialog_open = true;
            cx.notify();
        }
    }

    pub(super) fn handle_ipc_reply(&mut self, event: LibraryToViewer, cx: &mut Context<Self>) {
        if let Some(close_request_id) = self.close_after_reading_session
            && !matches!(
                &event,
                LibraryToViewer::ReadingSessionFinishedAck { request_id }
                    if *request_id == close_request_id
            )
        {
            return;
        }
        let request_id = match &event {
            LibraryToViewer::NavigateTo { request_id, .. }
            | LibraryToViewer::NoMoreBooks { request_id }
            | LibraryToViewer::AdjacentBooks { request_id, .. }
            | LibraryToViewer::ResponseViewerState { request_id, .. }
            | LibraryToViewer::FavoriteToggleResponse { request_id, .. }
            | LibraryToViewer::ApplyFilterTokenAck { request_id }
            | LibraryToViewer::ClearFilterAck { request_id }
            | LibraryToViewer::FilterStateResponse { request_id, .. }
            | LibraryToViewer::ReadingSessionFinishedAck { request_id }
            | LibraryToViewer::Deleted { request_id, .. }
            | LibraryToViewer::Error { request_id, .. } => *request_id,
        };
        let Some(request_kind) = self.pending_requests.remove(&request_id) else {
            return;
        };
        if let PendingViewerRequest::Navigation {
            source_generation,
            navigation_generation,
            open_attempt_id,
            ..
        } = &request_kind
        {
            if let LibraryToViewer::NavigateTo {
                path, book_state, ..
            } = &event
            {
                self.remember_book_navigation_response(BookNavigationResponse {
                    request_id,
                    open_attempt_id: *open_attempt_id,
                    source_generation: *source_generation,
                    navigation_generation: *navigation_generation,
                    path: path.clone(),
                    book_state: *book_state,
                });
            }
            if self.latest_navigation_request != Some(request_id)
                || *navigation_generation != self.navigation_generation
            {
                if self.latest_navigation_request == Some(request_id) {
                    self.latest_navigation_request = None;
                }
                return;
            }
            if matches!(&event, LibraryToViewer::Error { .. }) {
                self.latest_navigation_request = None;
            }
        }
        let response_matches = self.response_matches_request(&request_kind, &event);
        if !response_matches {
            if matches!(
                &request_kind,
                PendingViewerRequest::DeleteDialogProbe { .. }
            ) {
                self.delete_book_dialog_pending = false;
                self.show_error_feedback("Library connection unavailable", cx);
            }
            return;
        }
        self.dispatch_ipc_reply(event, request_kind, request_id, cx);
    }
}
