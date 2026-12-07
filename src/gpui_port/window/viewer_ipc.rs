use super::*;
use crate::domain::ipc_contract::RebuildOutcome;

struct ViewerBookDeletedNotification;

impl ViewerWindow {
    fn remember_navigation_target(&mut self, target: BookNavigationTarget) {
        if target.navigation_generation == self.navigation_generation
            && target.request_id > self.landed_navigation_request
            && self
                .last_resolved_navigation_target
                .as_ref()
                .is_none_or(|current| target.request_id > current.request_id)
        {
            self.last_resolved_navigation_target = Some(target);
        }
    }

    fn open_resolved_navigation_target(
        &mut self,
        request_id: u64,
        target: BookNavigationTarget,
        cx: &mut Context<Self>,
    ) {
        if (self.document.is_some() || self.pending_open_previous_document.is_some())
            && crate::util::path_eq::paths_equivalent_for_selection(&target.path, &self.source)
        {
            self.latest_navigation_request = None;
            self.cancel_navigation_open(cx);
            return;
        }
        let _ = self.notify_reading_session();
        self.set_current_favorite_state_for_path(&target.path, target.book_state.favorite_state);
        self.initial_book_state = None;
        self.open_navigation_target(NavigationOpenContext { request_id, target }, cx);
    }

    fn cancel_navigation_open(&mut self, cx: &mut Context<Self>) {
        if self.book_navigation_open_in_flight.is_some() {
            self.restore_after_navigation_open(None, cx);
            cx.notify();
        }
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
                    source,
                    generation,
                    next_book,
                },
                LibraryToViewer::Deleted {
                    request_id,
                    deleted_path,
                    next_path,
                    next_book_state,
                    spad_targets,
                    ..
                },
            ) => {
                *generation == self.open_generation
                    && crate::util::path_eq::paths_equivalent_for_selection(source, &self.source)
                    && crate::util::path_eq::paths_equivalent_for_selection(source, deleted_path)
                    && match (next_path, next_book_state) {
                        (Some(_), Some(_)) => *next_book,
                        (None, None) => spad_targets.is_none(),
                        _ => false,
                    }
                    && self.delete_dialog.as_ref().is_some_and(|dialog| {
                        dialog.request == Some(*request_id)
                            && dialog.generation == *generation
                            && dialog.path == *source
                            && matches!(dialog.kind, ViewerDeleteKind::Book)
                            && self.document.as_ref().is_some_and(|doc| {
                                doc.path == dialog.path
                                    && doc.opened_source_revision == dialog.revision
                            })
                    })
            }
            (
                PendingViewerRequest::RebuildPages { source, generation },
                LibraryToViewer::RebuildFinished { .. },
            ) => {
                *generation == self.open_generation
                    && crate::util::path_eq::paths_equivalent_for_selection(source, &self.source)
            }
            (
                PendingViewerRequest::DeleteDialogProbe {
                    source, generation, ..
                },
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
                PendingViewerRequest::DeleteDialogProbe {
                    source, generation, ..
                },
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
            (
                PendingViewerRequest::FilterState
                | PendingViewerRequest::ApplyFilter
                | PendingViewerRequest::ClearFilter,
                LibraryToViewer::Error { .. },
            ) => true,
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
            LibraryToViewer::NavigateTo { .. } => {
                if let Some(target) = self.last_resolved_navigation_target.clone()
                    && target.request_id == request_id
                {
                    self.open_resolved_navigation_target(request_id, target, cx);
                }
            }
            LibraryToViewer::NoMoreBooks { revision, .. } => {
                self.handle_no_more_books_reply(request_id, revision, request_kind, cx)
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
            LibraryToViewer::ApplyFilterTokenAck { active, .. }
            | LibraryToViewer::ClearFilterAck { active, .. }
            | LibraryToViewer::FilterStateResponse { active, .. } => {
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
            LibraryToViewer::RebuildFinished { outcome, .. } => match outcome {
                RebuildOutcome::OriginalIntact { message } => self
                    .resume_page_range_delete_after_failure(
                        format!("Archive rebuild stopped before completion.\n{message}"),
                        cx,
                    ),
                RebuildOutcome::InspectDisk { message } => {
                    self.freeze_page_range_rebuild(message, cx)
                }
                RebuildOutcome::Committed {
                    output,
                    reopen_allowed,
                    warning,
                } => {
                    let reopen_page = self.delete_dialog.as_ref().and_then(|dialog| match &dialog
                        .kind
                    {
                        ViewerDeleteKind::Range { reopen_page, .. } => Some(*reopen_page),
                        ViewerDeleteKind::Book => None,
                    });
                    self.dismiss_delete_dialog(cx);
                    self.clear_delete_range_selection(cx);
                    self.discard_reading_session_notification();
                    if let Some(doc) = self.document.as_ref() {
                        self.settings
                            .invalidate_document(&doc.path, doc.open_book.source());
                    }
                    self.retire_deleted_document();

                    let Some(reopen_page) = reopen_page.filter(|_| reopen_allowed) else {
                        let reason = warning.unwrap_or_else(|| {
                            "The archive was updated, but this Viewer could not reopen it.".into()
                        });
                        let message = format!("Archive updated: {}\n{reason}", output.display());
                        self.open_error = Some(message.clone());
                        self.show_error_feedback(message, cx);
                        cx.notify();
                        return;
                    };

                    self.set_current_favorite_state_for_path(&output, self.favorite_state);
                    self.initial_book_state = None;
                    self.begin_explicit_book_change();
                    self.open_with_navigation_context(
                        output.clone(),
                        Some(reopen_page),
                        false,
                        None,
                        Some(output.clone()),
                        cx,
                    );
                    if let Some(warning) = warning {
                        self.show_error_feedback(
                            format!("Archive updated: {}\n{warning}", output.display()),
                            cx,
                        );
                    }
                    cx.notify();
                }
            },
            LibraryToViewer::Deleted {
                request_id,
                settings_cleanup_error,
                next_path,
                next_book_state,
                spad_targets,
                ..
            } => {
                self.dismiss_delete_dialog(cx);
                if let Some(doc) = self.document.as_ref() {
                    self.settings
                        .invalidate_document(&doc.path, doc.open_book.source());
                }
                let delete_and_next = matches!(
                    &request_kind,
                    PendingViewerRequest::DeleteBook {
                        next_book: true,
                        ..
                    }
                );
                if delete_and_next
                    && let (Some(path), Some(book_state)) = (next_path, next_book_state)
                {
                    self.set_current_favorite_state_for_path(&path, book_state.favorite_state);
                    self.pending_delete_spad_targets = spad_targets.map(|targets| *targets);
                    self.open_with_options(
                        path,
                        book_state.start_page.map(|page| page as u32),
                        false,
                        cx,
                    );
                    self.retire_deleted_document();
                    if let Some(message) = settings_cleanup_error {
                        self.show_error_feedback(message, cx);
                        return;
                    }
                    self.book_deleted_notification_task = None;
                    let window_handle = self.window_handle;
                    let _ = cx.update_window(window_handle, |_, window, cx| {
                        window.push_notification(
                            Notification::info("Deleted 1 item(s)")
                                .id::<ViewerBookDeletedNotification>()
                                .autohide(false),
                            cx,
                        );
                    });
                    let timer = cx.background_executor().timer(Duration::from_millis(1500));
                    self.book_deleted_notification_task =
                        Some(cx.spawn(async move |_, cx: &mut AsyncApp| {
                            timer.await;
                            let _ = cx.update_window(window_handle, |_, window, cx| {
                                window.remove_notification::<ViewerBookDeletedNotification>(cx);
                            });
                        }));
                } else {
                    self.retire_deleted_document();
                    self.close_after_book_delete(request_id, cx);
                }
            }
            LibraryToViewer::Error {
                request_id,
                code,
                retryable,
            } => {
                tracing::warn!(request_id, code = ?code, retryable, "viewer.ipc.response.error");
                match request_kind {
                    PendingViewerRequest::RebuildPages { source, .. } => match code {
                        IpcErrorCode::FileNotFound | IpcErrorCode::InvalidRequest => {
                            self.resume_page_range_delete_after_failure(
                                format!(
                                    "{}\n{}",
                                    tr(self.app_settings.ui_language, TextKey::BookSourceChanged),
                                    source.display(),
                                ),
                                cx,
                            );
                        }
                        IpcErrorCode::BookOpenInViewer | IpcErrorCode::BookAccessBusy => {
                            let key = match code {
                                IpcErrorCode::BookOpenInViewer => TextKey::BookOpenInViewer,
                                _ => TextKey::BookAccessBusy,
                            };
                            self.resume_page_range_delete_after_failure(
                                format!(
                                    "{}\n{}",
                                    tr(self.app_settings.ui_language, key),
                                    source.display(),
                                ),
                                cx,
                            );
                        }
                        _ => self.freeze_page_range_rebuild(format!(
                            "Rebuild result is unconfirmed. Check the archive in Library before reopening.\n{}",
                            source.display(),
                        ), cx),
                    },
                    PendingViewerRequest::DeleteBook { source, .. } => {
                        self.dismiss_delete_dialog(cx);
                        let key = match code {
                            IpcErrorCode::BookOpenInViewer => TextKey::BookOpenInViewer,
                            IpcErrorCode::BookAccessBusy => TextKey::BookAccessBusy,
                            IpcErrorCode::InvalidRequest => TextKey::BookSourceChanged,
                            _ => TextKey::DeleteFailed,
                        };
                        self.show_error_feedback(
                            format!(
                                "{}\n{}",
                                tr(self.app_settings.ui_language, key),
                                source.display()
                            ),
                            cx,
                        );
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
                    PendingViewerRequest::ApplyFilter | PendingViewerRequest::ClearFilter => {
                        self.show_error_feedback(format!("Library request failed: {code:?}"), cx);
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
                        self.show_error_feedback(
                            "Deleting a book requires a connected Library",
                            cx,
                        );
                    }
                    _ => {
                        self.show_error_feedback(format!("Library request failed: {code:?}"), cx);
                        if self.document.is_none() && self.open_error.is_none() && self.source.exists() {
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

    fn close_after_book_delete(&mut self, request_id: u64, cx: &mut Context<Self>) {
        let (written, completion) = mpsc::channel();
        if let Some(sender) = &self.ipc_tx {
            let _ = sender.send(ViewerIpcWrite {
                message: ViewerToLibrary::ShowBookDeletedInLibrary { request_id },
                written: Some(written),
            });
        } else {
            drop(written);
        }
        self.closing_after_book_delete = true;
        let window_handle = self.window_handle;
        cx.spawn(async move |_, cx: &mut AsyncApp| {
            // Let the final process write reach the pipe before closing its last window.
            cx.background_spawn(async move {
                let _ = completion.recv_timeout(Duration::from_millis(800));
            })
            .await;
            let _ = cx.update_window(window_handle, |_, window, app| {
                crate::platform::close_window(window, app)
            });
        })
        .detach();
    }
    fn handle_no_more_books_reply(
        &mut self,
        request_id: u64,
        revision: u64,
        request_kind: PendingViewerRequest,
        cx: &mut Context<Self>,
    ) {
        let PendingViewerRequest::Navigation { forward, .. } = request_kind else {
            return;
        };
        self.latest_navigation_request = None;
        let target = self
            .last_resolved_navigation_target
            .clone()
            .filter(|target| target.revision == revision && target.request_id < request_id);
        if let Some(target) = target {
            // A burst can run past the end of the list while its last valid
            // target is still opening. Keep that one attempt running.
            if self
                .book_navigation_open_in_flight
                .as_ref()
                .is_none_or(|active| active.request_id != target.request_id)
            {
                self.open_resolved_navigation_target(request_id, target, cx);
            }
        } else if self
            .book_navigation_open_in_flight
            .as_ref()
            .is_some_and(|active| active.revision != revision)
        {
            self.cancel_navigation_open(cx);
        }
        self.show_error_feedback(
            tr(
                self.app_settings.ui_language,
                if forward {
                    TextKey::NoNextBook
                } else {
                    TextKey::NoPreviousBook
                },
            ),
            cx,
        );
        if self.document.is_none()
            && self.book_navigation_open_in_flight.is_none()
            && self.pending_open_previous_document.is_none()
        {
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
        } else if let PendingViewerRequest::DeleteDialogProbe {
            source,
            generation,
            revision,
        } = request_kind
        {
            let dialog = ViewerDeleteDialog {
                id: request_id,
                path: source,
                generation,
                revision,
                request: None,
                kind: ViewerDeleteKind::Book,
            };
            if self.has_library_capabilities() && self.delete_target_is_current(&dialog) {
                let viewer = cx.weak_entity();
                let _ = cx.update_window(self.window_handle, |_, window, cx| {
                    window.defer(cx, move |window, cx| {
                        let _ = viewer.update(cx, |this, cx| {
                            if !this.delete_probe_pending()
                                && this.has_library_capabilities()
                                && this.delete_target_is_current(&dialog)
                            {
                                this.open_delete_dialog(dialog, window, cx);
                            }
                        });
                    });
                });
            } else {
                self.show_error_feedback(
                    tr(self.app_settings.ui_language, TextKey::DeleteFailed),
                    cx,
                );
            }
        }
    }

    pub(super) fn handle_ipc_reply(&mut self, event: LibraryToViewer, cx: &mut Context<Self>) {
        if self.closing_after_book_delete {
            return;
        }
        if let Some(close_request_id) = self.close_after_reading_session
            && !matches!(
                &event,
                LibraryToViewer::ReadingSessionFinishedAck { request_id }
                    if *request_id == close_request_id
            )
            && !matches!(&event, LibraryToViewer::Deleted { .. })
        {
            return;
        }
        let request_id = match &event {
            LibraryToViewer::NavigateTo { request_id, .. }
            | LibraryToViewer::NoMoreBooks { request_id, .. }
            | LibraryToViewer::AdjacentBooks { request_id, .. }
            | LibraryToViewer::ResponseViewerState { request_id, .. }
            | LibraryToViewer::FavoriteToggleResponse { request_id, .. }
            | LibraryToViewer::ApplyFilterTokenAck { request_id, .. }
            | LibraryToViewer::ClearFilterAck { request_id, .. }
            | LibraryToViewer::FilterStateResponse { request_id, .. }
            | LibraryToViewer::ReadingSessionFinishedAck { request_id }
            | LibraryToViewer::RebuildFinished { request_id, .. }
            | LibraryToViewer::Deleted { request_id, .. }
            | LibraryToViewer::Error { request_id, .. } => *request_id,
        };
        let Some(request_kind) = self.pending_requests.get(&request_id) else {
            return;
        };
        let destructive = matches!(
            request_kind,
            PendingViewerRequest::DeleteBook { .. } | PendingViewerRequest::RebuildPages { .. }
        );
        if destructive
            && (!self.delete_dialog_pending(request_id)
                || !self.response_matches_request(request_kind, &event))
        {
            return;
        }
        let Some(request_kind) = self.pending_requests.remove(&request_id) else {
            return;
        };
        if let PendingViewerRequest::Navigation {
            navigation_generation,
            ..
        } = &request_kind
        {
            if let LibraryToViewer::NavigateTo {
                path,
                book_state,
                revision,
                ..
            } = &event
            {
                self.remember_navigation_target(BookNavigationTarget {
                    request_id,
                    revision: *revision,
                    navigation_generation: *navigation_generation,
                    path: path.clone(),
                    book_state: *book_state,
                });
            }
            if request_id <= self.landed_navigation_request
                || self.latest_navigation_request != Some(request_id)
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
                self.show_error_feedback("Library connection unavailable", cx);
            }
            return;
        }
        self.dispatch_ipc_reply(event, request_kind, request_id, cx);
    }
}
