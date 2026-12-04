use super::*;
use crate::domain::ipc_contract::{RebuildOutcome, unix_time_ms};

struct RebuildSelectedImagesRequest<'a> {
    request_id: u64,
    current: &'a Path,
    book_id: &'a BookId,
    delete_entries: Vec<String>,
    owner: (Option<u32>, [u8; 16]),
    expires_at_unix_ms: u64,
}

impl LibraryWindow {
    pub(super) fn set_search_input_value(&mut self, value: String, cx: &mut Context<Self>) {
        self.pending_search_input_value = Some(value.clone());
        let search = self.search.clone();
        let window_handle = self.window_handle;
        if cx
            .update_window(window_handle, move |_, window, cx| {
                search.update(cx, |state, cx| state.set_value(value, window, cx));
            })
            .is_ok()
        {
            self.pending_search_input_value = None;
        }
    }

    pub(super) fn listen_ipc(
        &mut self,
        rx: mpsc::Receiver<LibraryIpcRequest>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |weak: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut receiver = rx;
            loop {
                let (r, event) = cx
                    .background_spawn(async move {
                        let event = receiver.recv();
                        if let Ok(LibraryIpcRequest {
                            message:
                                ViewerToLibrary::ReadingSessionFinished {
                                    book_path,
                                    source: Some(source),
                                    displayed_any_page,
                                    reached_end,
                                    resume_page,
                                    page_count,
                                    ..
                                },
                            ..
                        }) = &event
                        {
                            SettingsStore::update_reading_session_on_disk(
                                book_path,
                                source,
                                *displayed_any_page,
                                *reached_end,
                                *resume_page,
                                *page_count,
                            );
                        }
                        (receiver, event)
                    })
                    .await;
                receiver = r;
                let Ok(event) = event else {
                    break;
                };
                if weak
                    .update(cx, |this, cx| this.handle_ipc(event, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn image_order_snapshot_from_entries(
        &self,
        start_image: &Path,
    ) -> Option<ImageOrderSnapshot> {
        let folder = start_image.parent()?.to_path_buf();
        let ordered_images = self
            .model
            .visible
            .iter()
            .filter_map(|index| self.model.entries.get(*index))
            .filter_map(|entry| match entry {
                LibraryEntry::ImageFile(meta)
                    if meta.path.parent().is_some_and(|parent| {
                        crate::util::path_eq::paths_equivalent_for_selection(parent, &folder)
                    }) =>
                {
                    Some(meta.path.as_ref().to_path_buf())
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        if ordered_images.is_empty()
            || !ordered_images
                .iter()
                .any(|path| crate::util::path_eq::paths_equivalent_for_selection(path, start_image))
        {
            return None;
        }
        Some(ImageOrderSnapshot {
            folder,
            start_image: start_image.to_path_buf(),
            ordered_images,
        })
    }

    pub(super) fn adjacent_for_path(&self, path: PathBuf) -> AdjacentBook {
        crate::infra::ipc::adjacent_book_for_path(
            &self.model.favorites,
            path,
            self.app_settings.resume_from_last_reading_position,
        )
    }

    pub(super) fn handle_ipc(&mut self, event: LibraryIpcRequest, cx: &mut Context<Self>) {
        let current = event.current_path;
        let launch_image_order_snapshot = event.initial_image_order_snapshot;
        let mut rebuilt_viewer_path = None;
        let response = match event.message {
            ViewerToLibrary::RequestViewerState {
                request_id,
                current_path,
            } => {
                let image_order_snapshot = launch_image_order_snapshot
                    .filter(|snapshot| {
                        crate::util::path_eq::paths_equivalent_for_selection(
                            &snapshot.start_image,
                            &current_path,
                        )
                    })
                    .or_else(|| self.image_order_snapshot_from_entries(&current));
                let state_path = image_order_snapshot
                    .as_ref()
                    .map(|snapshot| snapshot.start_image.as_path())
                    .unwrap_or(current_path.as_path());
                Some(LibraryToViewer::ResponseViewerState {
                    request_id,
                    book_state: crate::infra::ipc::viewer_book_state_for_path(
                        &self.model.favorites,
                        state_path,
                        self.app_settings.resume_from_last_reading_position,
                        None,
                    ),
                    image_order_snapshot,
                })
            }
            ViewerToLibrary::RequestNextBook { .. }
            | ViewerToLibrary::RequestPrevBook { .. }
            | ViewerToLibrary::RequestAdjacentBooks { .. } => unreachable!("pipe navigation read"),
            ViewerToLibrary::FavoriteToggle {
                request_id,
                current_path,
            } => {
                let state = self.model.toggle_favorite(&current_path);
                cx.notify();
                Some(match state {
                    Some(crate::infra::favorite_store::FavoriteState::Favorite) => {
                        LibraryToViewer::FavoriteToggleResponse {
                            request_id,
                            favorite_state: ViewerFavoriteState::On,
                        }
                    }
                    Some(crate::infra::favorite_store::FavoriteState::NotFavorite) => {
                        LibraryToViewer::FavoriteToggleResponse {
                            request_id,
                            favorite_state: ViewerFavoriteState::Off,
                        }
                    }
                    None => LibraryToViewer::Error {
                        request_id,
                        code: if current_path.exists() {
                            IpcErrorCode::Unknown
                        } else {
                            IpcErrorCode::FileNotFound
                        },
                        retryable: false,
                    },
                })
            }
            ViewerToLibrary::RequestFilterState { request_id } => {
                Some(LibraryToViewer::FilterStateResponse {
                    request_id,
                    active: !self.model.keyword.is_empty(),
                })
            }
            ViewerToLibrary::ApplyFilterToken { request_id, token } => {
                self.set_search_input_value(token.clone(), cx);
                self.model.session.left_pane_tab = LeftPaneTab::Library;
                self.apply_library_filter(token, false, cx);
                // The filter rebuild publishes the navigation snapshot synchronously.
                Some(LibraryToViewer::ApplyFilterTokenAck {
                    request_id,
                    active: !self.model.keyword.is_empty(),
                })
            }
            ViewerToLibrary::ClearFilter { request_id } => {
                self.set_search_input_value(String::new(), cx);
                self.model.session.left_pane_tab = LeftPaneTab::Library;
                self.apply_library_filter(String::new(), false, cx);
                Some(LibraryToViewer::ClearFilterAck {
                    request_id,
                    active: !self.model.keyword.is_empty(),
                })
            }
            ViewerToLibrary::ReadingSessionFinished { request_id, .. } => {
                self.model.reload_book_settings();
                self.model.rebuild_visible();
                cx.notify();
                Some(LibraryToViewer::ReadingSessionFinishedAck { request_id })
            }
            ViewerToLibrary::SourceChanged { path } => {
                if path.parent().is_some_and(|source_parent| {
                    crate::util::path_eq::paths_equivalent_for_selection(
                        source_parent,
                        self.model.root.as_path(),
                    )
                }) {
                    if self.model.is_scanning {
                        self.pending_source_changed_refresh = Some(self.model.root.clone());
                    } else {
                        self.reload_current_directory(cx);
                    }
                }
                None
            }
            ViewerToLibrary::BookNavigationLanded { path, .. } => {
                self.model.record_book_open(&path);
                self.pending_navigation_selection = Some(path);
                cx.notify();
                None
            }
            ViewerToLibrary::CoverChanged { current_path } => {
                self.refresh_for_cover_changed(&current_path, cx);
                cx.notify();
                None
            }
            ViewerToLibrary::DeleteOpenedBook {
                request_id,
                book_id,
                path,
                owner_token,
                next_book,
            } => self.handle_delete_book_ipc(
                request_id,
                &path,
                &book_id,
                next_book,
                (event.delete_peer_pid, owner_token),
                cx,
            ),
            ViewerToLibrary::RebuildSelectedImagesAsCbzAndNext {
                request_id,
                book_id,
                path,
                owner_token,
                expires_at_unix_ms,
                delete_entries,
            } => {
                let (response, open_path) = self.handle_rebuild_selected_images_ipc(
                    RebuildSelectedImagesRequest {
                        request_id,
                        current: &path,
                        book_id: &book_id,
                        delete_entries,
                        owner: (event.delete_peer_pid, owner_token),
                        expires_at_unix_ms,
                    },
                    cx,
                );
                rebuilt_viewer_path = open_path;
                response
            }
            ViewerToLibrary::ShowBookDeletedInLibrary { .. } => {
                let _ = cx.update_window(self.window_handle, |_, window, cx| {
                    self.show_library_notification("Deleted 1 item(s)", None, window, cx);
                });
                None
            }
            ViewerToLibrary::Closed => None,
        };
        let _ = event.respond.send(response);
        if let Some(path) = rebuilt_viewer_path {
            self.model.record_book_open(&path);
            self.launch_viewer_process(
                ViewerProcessLaunch {
                    path: path.clone(),
                    status_path: path,
                    start_page: None,
                    snapshot_only: false,
                    connect_library: true,
                    ipc_initial_path: None,
                    image_order_snapshot: None,
                    geometry: self.viewer_launch_geometry,
                    error_context: "Archive updated. Rebuilt Viewer startup",
                    confirm_open: true,
                    resources: self.resources.clone(),
                    app_settings: self.app_settings.clone(),
                    settings_revision: self.settings_revision,
                },
                cx,
            );
        }
    }

    pub(super) fn handle_delete_book_ipc(
        &mut self,
        request_id: u64,
        current: &Path,
        book_id: &BookId,
        continue_reading: bool,
        owner: (Option<u32>, [u8; 16]),
        cx: &mut Context<Self>,
    ) -> Option<LibraryToViewer> {
        if !crate::domain::archive::is_requested_book_current(current, book_id) {
            return Some(LibraryToViewer::Error {
                request_id,
                code: IpcErrorCode::FileNotFound,
                retryable: false,
            });
        }
        let (Some(peer_pid), owner_token) = owner else {
            return Some(LibraryToViewer::Error {
                request_id,
                code: IpcErrorCode::InvalidRequest,
                retryable: false,
            });
        };
        use crate::gpui_port::book_access::{AccessError, DeleteGuard};
        let (delete_guard, was_directory) = match DeleteGuard::for_viewer(
            current,
            peer_pid,
            owner_token,
        ) {
            Ok(guard) => guard,
            Err(error) => {
                tracing::warn!(?error, path = %current.display(), "Viewer delete protection refused request");
                return Some(LibraryToViewer::Error {
                    request_id,
                    code: match error {
                        AccessError::Open(_) => IpcErrorCode::BookOpenInViewer,
                        AccessError::Busy(_) => IpcErrorCode::BookAccessBusy,
                        AccessError::Changed(_) => IpcErrorCode::InvalidRequest,
                        _ => IpcErrorCode::DeleteFailed,
                    },
                    retryable: false,
                });
            }
        };
        let books = continue_reading.then(|| self.model.navigation_books_for_delete(current));
        let next_path = books.as_ref().and_then(|books| {
            crate::util::book_nav::available_navigation_target_path(
                books,
                current,
                crate::util::book_nav::NavDirection::Next,
            )
            .or_else(|| {
                crate::util::book_nav::available_navigation_target_path(
                    books,
                    current,
                    crate::util::book_nav::NavDirection::Previous,
                )
            })
        });
        let saved =
            crate::domain::archive_settings::SavedBookPaths::load(self.model.book_settings.paths());
        let settings = saved.capture(current, was_directory, delete_guard.removal_key(current));
        let result = if was_directory {
            std::fs::remove_dir_all(current)
        } else {
            std::fs::remove_file(current)
        };
        match result {
            Ok(()) => {
                let incarnation = delete_guard.record_removal(current);
                let (paths, resolution) = settings.removed_paths(false, None);
                let purge = self.purge_deleted_book_settings(&paths);
                let purge = saved
                    .read_error
                    .map_or(Ok(()), Err)
                    .and(resolution)
                    .and(purge);
                let settings_cleanup_error = incarnation
                    .map_err(anyhow::Error::from)
                    .and(purge)
                    .err()
                    .map(|error| {
                        format!(
                            "Book deleted. Book settings cleanup failed: {}\n{error:#}",
                            current.display()
                        )
                    });
                if let Some(message) = &settings_cleanup_error {
                    self.status = message.clone();
                    let _ = cx.update_window(self.window_handle, |_, window, cx| {
                        self.show_library_notification(message.clone(), None, window, cx);
                    });
                }
                self.cleanup_deleted_path(current, was_directory, true, cx);
                let target = next_path.map(|path| self.adjacent_for_path(path));
                let spad_targets = target.as_ref().map(|target| {
                    let books = books.as_deref().unwrap_or(&[]);
                    let (prev_path, next_path) =
                        LibraryModel::adjacent_books_after_removing_from_order(
                            books,
                            current,
                            &target.path,
                        );
                    Box::new(DeleteAndNextSpadTargets {
                        prev: prev_path.map(|path| self.adjacent_for_path(path)),
                        next: next_path.map(|path| self.adjacent_for_path(path)),
                    })
                });
                if let Some(target) = target.as_ref() {
                    self.model.record_book_open(&target.path);
                    self.model.session.selected_path =
                        Some(target.path.to_string_lossy().into_owned());
                    self.pending_navigation_selection = Some(target.path.clone());
                } else {
                    if self.model.entries.is_empty() {
                        self.model.session.selected_path = None;
                    }
                }
                self.model.session.save_library_fields();
                cx.notify();
                Some(LibraryToViewer::Deleted {
                    request_id,
                    deleted_path: current.to_path_buf(),
                    settings_cleanup_error,
                    next_path: target.as_ref().map(|book| book.path.clone()),
                    next_book_state: target.as_ref().map(|book| book.book_state),
                    spad_targets: continue_reading.then_some(spad_targets).flatten(),
                })
            }
            Err(_) => {
                if was_directory {
                    let (paths, resolution) = settings.removed_paths(true, None);
                    let purge = self.purge_deleted_book_settings(&paths);
                    if let Err(error) = saved
                        .read_error
                        .map_or(Ok(()), Err)
                        .and(resolution)
                        .and(purge)
                    {
                        tracing::warn!(%error, path = %current.display(), "partial delete settings cleanup failed");
                    }
                }
                Some(LibraryToViewer::Error {
                    request_id,
                    code: IpcErrorCode::DeleteFailed,
                    retryable: false,
                })
            }
        }
    }

    fn handle_rebuild_selected_images_ipc(
        &mut self,
        request: RebuildSelectedImagesRequest<'_>,
        cx: &mut Context<Self>,
    ) -> (Option<LibraryToViewer>, Option<PathBuf>) {
        use crate::gpui_port::book_access::DeleteGuard;
        use crate::infra::archive::{
            cbz_rebuild::{
                finalize_cbz_rebuild_prepared_tmp, log_cbz_rebuild_transaction_failure,
                prepare_cbz_rebuild_tmp,
            },
            cbz_rebuild_transaction::CbzRebuildTransactionFailure,
        };

        let RebuildSelectedImagesRequest {
            request_id,
            current,
            book_id,
            delete_entries,
            owner,
            expires_at_unix_ms,
        } = request;

        let finish = |outcome, open| {
            (
                Some(LibraryToViewer::RebuildFinished {
                    request_id,
                    outcome,
                }),
                open,
            )
        };
        let rejected = |message: String| finish(RebuildOutcome::OriginalIntact { message }, None);
        let denied = |code| {
            (
                Some(LibraryToViewer::Error {
                    request_id,
                    code,
                    retryable: false,
                }),
                None,
            )
        };
        let expired = || unix_time_ms() >= expires_at_unix_ms;
        if expired() {
            return rejected("The rebuild request expired before it started.".into());
        }
        let (Some(peer_pid), token) = owner else {
            return denied(IpcErrorCode::InvalidRequest);
        };
        if !crate::domain::archive::is_requested_book_current(current, book_id) {
            return denied(IpcErrorCode::InvalidRequest);
        }
        let Some(mut entry) = self
            .model
            .entries
            .iter()
            .find(|entry| {
                matches!(entry, LibraryEntry::Archive(_))
                    && crate::util::path_eq::paths_equivalent_for_selection(entry.path(), current)
                    && entry.thumb_id().as_ref() == Some(book_id)
            })
            .cloned()
        else {
            return denied(IpcErrorCode::FileNotFound);
        };
        if let LibraryEntry::Archive(meta) = &mut entry {
            meta.path = current.into();
        }
        let plan = match crate::domain::archive::plan_cbz_rebuild_for_library_entry(
            &entry,
            crate::domain::archive::CbzRebuildPlanOptions {
                delete_entries,
                remaining_image_entries_after_delete: None,
            },
        ) {
            Ok(plan) => plan,
            Err(error) => return rejected(error.to_string()),
        };
        let (guard, output_key) =
            match DeleteGuard::for_rebuild(current, &plan.output_path, peer_pid, token) {
                Ok(guard) => guard,
                Err(error) => {
                    return rejected(error.feedback(self.app_settings.ui_language, current));
                }
            };
        if expired() {
            return rejected("The rebuild request expired before it started.".into());
        }
        let output = plan.output_path.clone();
        let saved =
            crate::domain::archive_settings::SavedBookPaths::load(self.model.book_settings.paths());
        let settings = saved.capture(current, false, guard.removal_key(current));
        let output_settings = saved.capture(&output, false, &output_key);
        let prepared = match prepare_cbz_rebuild_tmp(plan) {
            Ok(prepared) => prepared,
            Err(error) => return rejected(format!("{error:#}")),
        };
        if let Err(error) = guard.verify_rebuild_source(current) {
            if let Err(cleanup) = std::fs::remove_file(&prepared.plan.tmp_path) {
                tracing::warn!(%cleanup, path = %prepared.plan.tmp_path.display(), "rebuild temp cleanup failed");
            }
            return rejected(error.feedback(self.app_settings.ui_language, current));
        }
        let committed = finalize_cbz_rebuild_prepared_tmp(prepared);
        let committed = match committed {
            Ok(committed) => committed,
            Err(error) => {
                log_cbz_rebuild_transaction_failure(&error);
                if !matches!(error, CbzRebuildTransactionFailure::RecoveryRequired { .. })
                    && guard.verify_rebuild_source(current).is_ok()
                {
                    return rejected(error.to_string());
                }
                let message = format!(
                    "Rebuild result requires inspection. Check the source, output and backup in Library before reopening.\n{error}"
                );
                self.status = message.clone();
                cx.notify();
                return finish(RebuildOutcome::InspectDisk { message }, None);
            }
        };

        let books = self.model.navigation_books_for_delete(current);
        let next_path = crate::util::book_nav::move_target_path(
            &books,
            current,
            crate::util::book_nav::NavDirection::Next,
            false,
        )
        .or_else(|| {
            crate::util::book_nav::move_target_path(
                &books,
                current,
                crate::util::book_nav::NavDirection::Previous,
                false,
            )
        });

        // The transaction has changed the archive on disk. Retire the old
        // incarnation and clear resume before scanning or launching the output.
        let incarnation = guard.record_removal(current);
        let replacement = std::fs::canonicalize(&output);
        let resolved_output = replacement.as_deref().ok();
        let (mut paths, resolution) = settings.removed_paths(false, resolved_output);
        let (output_paths, output_resolution) =
            output_settings.removed_paths(false, resolved_output);
        paths.extend(output_paths);
        let purge = self.purge_deleted_book_settings(&paths);
        let cleanup = incarnation
            .map_err(anyhow::Error::from)
            .and(saved.read_error.map_or(Ok(()), Err))
            .and(replacement.map(|_| ()).map_err(anyhow::Error::from))
            .and(resolution)
            .and(output_resolution)
            .and(purge);

        self.cleanup_deleted_path(current, false, true, cx);
        self.model.session.save_library_fields();
        let scan = match crate::infra::fs::scanner::scan_path(&output) {
            Ok(Some(entry @ LibraryEntry::Archive(_))) => Ok(entry),
            Ok(_) => Err(anyhow::anyhow!("Rebuild output did not scan as an archive")),
            Err(error) => Err(error),
        };
        let mut warnings = committed
            .cleanup_warnings
            .iter()
            .map(|issue| format!("Backup cleanup failed at {}. {issue}", issue.path.display()))
            .collect::<Vec<_>>();
        let scan_ok = match scan {
            Ok(rebuilt_entry) => {
                let rebuilt_book_id = rebuilt_entry.thumb_id();
                self.model.register_rebuilt_entry(current, rebuilt_entry);
                if entry.thumb_id() != rebuilt_book_id
                    && let Some(id) = entry.thumb_id()
                {
                    self.update_background_thumbnail_job_for(&id, cx);
                }
                if let Some(id) = rebuilt_book_id {
                    self.update_background_thumbnail_job_for(&id, cx);
                }
                true
            }
            Err(error) => {
                let error = crate::infra::archive::cbz_rebuild::committed_cbz_rebuild_sync_error(
                    &output, error,
                );
                warnings.push(format!(
                    "Could not rescan the output. Refresh Library before opening it.\n{error:#}"
                ));
                false
            }
        };
        let cleanup_ok = match cleanup {
            Ok(()) => true,
            Err(error) => {
                warnings.push(format!("Could not clear old book settings. Check book settings before reopening the output.\n{error:#}"));
                false
            }
        };
        let next = (scan_ok && cleanup_ok)
            .then(|| next_path.map(|path| self.adjacent_for_path(path)))
            .flatten();
        if let Some(adjacent) = &next {
            self.model.record_book_open(&adjacent.path);
            self.pending_navigation_selection = Some(adjacent.path.clone());
        }
        let warning = (!warnings.is_empty()).then(|| warnings.join("\n"));
        self.status = warning.as_ref().map_or_else(
            || format!("{} entries", self.model.visible_count()),
            |warning| format!("Archive updated: {}\n{warning}", output.display()),
        );
        cx.notify();
        let open = (scan_ok && cleanup_ok && self.app_settings.open_rebuilt_cbz_in_new_viewer)
            .then(|| output.clone());
        finish(
            RebuildOutcome::Committed {
                output,
                next,
                warning,
            },
            open,
        )
    }
}
