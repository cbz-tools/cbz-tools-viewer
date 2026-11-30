use super::*;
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

    pub(super) fn navigation_target(
        &self,
        current: &Path,
        step: isize,
    ) -> Option<(PathBuf, ViewerBookState)> {
        let path = self.model.adjacent_book(current, step)?;
        let state = crate::infra::ipc::viewer_book_state_for_path(
            &self.model.favorites,
            &path,
            self.app_settings.resume_from_last_reading_position,
            None,
        );
        Some((path, state))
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
            ViewerToLibrary::RequestNextBook { request_id } => {
                Some(match self.navigation_target(&current, 1) {
                    Some((path, book_state)) => {
                        self.pending_navigation_selection = Some(path.clone());
                        cx.notify();
                        LibraryToViewer::NavigateTo {
                            request_id,
                            path,
                            book_state,
                        }
                    }
                    None => LibraryToViewer::NoMoreBooks { request_id },
                })
            }
            ViewerToLibrary::RequestPrevBook { request_id } => {
                Some(match self.navigation_target(&current, -1) {
                    Some((path, book_state)) => {
                        self.pending_navigation_selection = Some(path.clone());
                        cx.notify();
                        LibraryToViewer::NavigateTo {
                            request_id,
                            path,
                            book_state,
                        }
                    }
                    None => LibraryToViewer::NoMoreBooks { request_id },
                })
            }
            ViewerToLibrary::RequestAdjacentBooks { request_id, kind } => {
                if kind == AdjacentBooksKind::DeleteDialog {
                    Some(LibraryToViewer::AdjacentBooks {
                        request_id,
                        kind,
                        prev: None,
                        next: None,
                    })
                } else {
                    let (prev, next) = self.model.adjacent_books(&current);
                    let settings = (prev.is_some() || next.is_some()).then(SettingsStore::load);
                    let make = |path| {
                        crate::infra::ipc::adjacent_book_with_settings(
                            &self.model.favorites,
                            path,
                            self.app_settings.resume_from_last_reading_position,
                            settings.as_ref().expect("neighbor settings"),
                        )
                    };
                    Some(LibraryToViewer::AdjacentBooks {
                        request_id,
                        kind,
                        prev: prev.map(&make),
                        next: next.map(make),
                    })
                }
            }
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
                Some(LibraryToViewer::ApplyFilterTokenAck { request_id })
            }
            ViewerToLibrary::ClearFilter { request_id } => {
                self.set_search_input_value(String::new(), cx);
                self.model.session.left_pane_tab = LeftPaneTab::Library;
                self.apply_library_filter(String::new(), false, cx);
                Some(LibraryToViewer::ClearFilterAck { request_id })
            }
            ViewerToLibrary::ReadingSessionFinished {
                request_id,
                book_path,
                displayed_any_page,
                reached_end,
                resume_page,
                page_count,
            } => {
                SettingsStore::update_reading_session_on_disk(
                    &book_path,
                    displayed_any_page,
                    reached_end,
                    resume_page,
                    page_count,
                );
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
                cx.notify();
                None
            }
            ViewerToLibrary::CoverChanged { current_path } => {
                self.refresh_for_cover_changed(&current_path, cx);
                cx.notify();
                None
            }
            ViewerToLibrary::Delete {
                request_id,
                book_id,
            } => self.handle_delete_book_ipc(request_id, &current, &book_id, false, cx),
            ViewerToLibrary::DeleteAndNext {
                request_id,
                book_id,
            } => self.handle_delete_book_ipc(request_id, &current, &book_id, true, cx),
            ViewerToLibrary::RebuildSelectedImagesAsCbzAndNext {
                request_id,
                book_id,
                delete_entries,
            } => {
                let (response, open_path) = self.handle_rebuild_selected_images_ipc(
                    request_id,
                    &current,
                    &book_id,
                    &delete_entries,
                    cx,
                );
                rebuilt_viewer_path = open_path;
                response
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
                    error_context: "Launch rebuilt viewer",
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
        cx: &mut Context<Self>,
    ) -> Option<LibraryToViewer> {
        if !crate::domain::archive::is_requested_book_current(current, book_id) {
            return Some(LibraryToViewer::Error {
                request_id,
                code: IpcErrorCode::FileNotFound,
                retryable: false,
            });
        }
        let was_directory = current.is_dir();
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
        match crate::infra::fs::delete_path(current) {
            Ok(()) => {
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
                    next_path: target.as_ref().map(|book| book.path.clone()),
                    next_book_state: target.as_ref().map(|book| book.book_state),
                    spad_targets: continue_reading.then_some(spad_targets).flatten(),
                })
            }
            Err(_) => Some(LibraryToViewer::Error {
                request_id,
                code: IpcErrorCode::DeleteFailed,
                retryable: false,
            }),
        }
    }

    pub(super) fn handle_rebuild_selected_images_ipc(
        &mut self,
        request_id: u64,
        current: &Path,
        book_id: &BookId,
        delete_entries: &[String],
        cx: &mut Context<Self>,
    ) -> (Option<LibraryToViewer>, Option<PathBuf>) {
        if !crate::domain::archive::is_requested_book_current(current, book_id) {
            return (
                Some(LibraryToViewer::Error {
                    request_id,
                    code: IpcErrorCode::FileNotFound,
                    retryable: false,
                }),
                None,
            );
        }
        let Some(entry) = self
            .model
            .entries
            .iter()
            .find(|entry| {
                crate::util::path_eq::paths_equivalent_for_selection(entry.path(), current)
                    && entry.thumb_id().as_ref() == Some(book_id)
            })
            .cloned()
        else {
            return (
                Some(LibraryToViewer::Error {
                    request_id,
                    code: IpcErrorCode::FileNotFound,
                    retryable: false,
                }),
                None,
            );
        };
        if !matches!(entry, LibraryEntry::Archive(_)) {
            return (
                Some(LibraryToViewer::Error {
                    request_id,
                    code: IpcErrorCode::FileNotFound,
                    retryable: false,
                }),
                None,
            );
        }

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
        let options = crate::domain::archive::CbzRebuildPlanOptions {
            delete_entries: delete_entries.to_vec(),
            remaining_image_entries_after_delete: None,
        };
        let rebuild_result =
            crate::infra::archive::cbz_rebuild::rebuild_cbz_archive(&entry, options);
        match rebuild_result {
            Ok((rebuilt_path, rebuilt_entry)) => {
                let previous_book_id = entry.thumb_id();
                self.cleanup_deleted_path(current, false, true, cx);
                self.model.session.save_library_fields();
                let rebuilt_book_id = rebuilt_entry.thumb_id();
                self.model.register_rebuilt_entry(current, rebuilt_entry);
                if previous_book_id != rebuilt_book_id
                    && let Some(id) = previous_book_id.as_ref()
                {
                    self.update_background_thumbnail_job_for(id, cx);
                }
                if let Some(id) = rebuilt_book_id.as_ref() {
                    self.update_background_thumbnail_job_for(id, cx);
                }
                let next = next_path.map(|path| self.adjacent_for_path(path));
                if let Some(adjacent) = next.as_ref() {
                    self.model.record_book_open(&adjacent.path);
                    self.pending_navigation_selection = Some(adjacent.path.clone());
                }
                self.status = format!("{} entries", self.model.visible_count());
                cx.notify();
                let open_rebuilt_path = self
                    .app_settings
                    .open_rebuilt_cbz_in_new_viewer
                    .then_some(rebuilt_path);

                (
                    Some(match next {
                        Some(adjacent) => LibraryToViewer::NavigateTo {
                            request_id,
                            path: adjacent.path,
                            book_state: adjacent.book_state,
                        },
                        None => LibraryToViewer::NoMoreBooks { request_id },
                    }),
                    open_rebuilt_path,
                )
            }
            Err(error) => {
                self.status = format!("Page rebuild failed: {error:#}");
                tracing::warn!(
                    request_id,
                    path = %current.display(),
                    error = %error,
                    "viewer.ipc.rebuild_selected_images_as_cbz_and_next.failed"
                );
                (
                    Some(LibraryToViewer::Error {
                        request_id,
                        code: IpcErrorCode::Unknown,
                        retryable: false,
                    }),
                    None,
                )
            }
        }
    }
}
