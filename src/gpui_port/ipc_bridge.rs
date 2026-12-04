//! Bidirectional named-pipe adapter for the Original IPC contract.
//! The pipe serialization, size limits and security properties remain those of
//! infra::ipc; no second wire protocol is introduced by GPUI.
//!
//! Background threads never touch GPUI widgets or LibraryModel directly.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    time::Duration,
};

use crate::{
    domain::{
        archive_settings::{SettingsStore, book_settings_path},
        ipc_contract::{
            AdjacentBook, AdjacentBooksKind, ImageOrderSnapshot, LibraryToViewer,
            ViewerFavoriteState, ViewerToLibrary,
        },
    },
    gpui_port::library_model::{NavigationSnapshot, NavigationSnapshotReader},
    infra::ipc::{IpcClient, IpcServer},
};
use anyhow::{Context as _, Result};

pub struct LibraryIpcRequest {
    pub current_path: PathBuf,
    pub delete_peer_pid: Option<u32>,
    pub message: ViewerToLibrary,
    pub initial_image_order_snapshot: Option<ImageOrderSnapshot>,
    pub respond: mpsc::Sender<Option<LibraryToViewer>>,
}

pub fn create_library_server() -> Result<(IpcServer, String)> {
    let server = IpcServer::with_generated_name()?;
    let pipe_name = server.pipe_name().to_owned();
    Ok((server, pipe_name))
}

pub fn start_library_server(
    server: IpcServer,
    launched_viewer_pid: u32,
    initial_book: PathBuf,
    ui_tx: mpsc::Sender<LibraryIpcRequest>,
    initial_image_order_snapshot: Option<ImageOrderSnapshot>,
    startup_notice: Option<mpsc::Sender<Result<()>>>,
    navigation_snapshot: NavigationSnapshotReader,
) -> Result<()> {
    std::thread::Builder::new()
        .name("gpui-library-pipe".into())
        .spawn(move || {
            let mut connection = match server.accept() {
                Ok(connection) => connection,
                Err(error) => {
                    if let Some(notice) = startup_notice {
                        let _ = notice.send(Err(error));
                    }
                    return;
                }
            };
            // Only the launched child can ask to exclude one of its open books.
            let delete_peer_pid = connection
                .client_process_id()
                .ok()
                .filter(|pid| *pid == launched_viewer_pid);
            if let Some(notice) = startup_notice {
                let result = if delete_peer_pid.is_some() {
                    Ok(())
                } else {
                    Err(anyhow::anyhow!(
                        "Rebuilt Viewer startup pipe peer did not match the launched process"
                    ))
                };
                let _ = notice.send(result);
            }
            let mut current_path = initial_book;
            let mut cursor: Option<NavigationCursor> = None;
            let mut launch_image_order_snapshot = initial_image_order_snapshot;
            let mut closing_delete_request = None;
            loop {
                let Ok(message) = connection.recv_from_viewer() else {
                    return;
                };
                if matches!(message, ViewerToLibrary::Closed) {
                    return;
                }
                match &message {
                    ViewerToLibrary::ShowBookDeletedInLibrary { request_id } => {
                        if closing_delete_request != Some(*request_id) {
                            continue;
                        }
                        closing_delete_request = None;
                    }
                    ViewerToLibrary::DeleteOpenedBook { .. } => {
                        closing_delete_request = None;
                    }
                    _ => {}
                }
                if let Some(response) = resolve_navigation_read(
                    &navigation_snapshot,
                    &mut cursor,
                    &current_path,
                    &message,
                ) {
                    if connection.send_to_viewer(&response).is_err() {
                        return;
                    }
                    continue;
                }
                if let ViewerToLibrary::BookNavigationLanded { path, .. } = &message {
                    current_path = path.clone();
                }
                let one_way = matches!(
                    &message,
                    ViewerToLibrary::SourceChanged { .. }
                        | ViewerToLibrary::CoverChanged { .. }
                        | ViewerToLibrary::BookNavigationLanded { .. }
                        | ViewerToLibrary::ShowBookDeletedInLibrary { .. },
                );
                let initial_image_order_snapshot =
                    if matches!(&message, ViewerToLibrary::RequestViewerState { .. }) {
                        launch_image_order_snapshot.take()
                    } else {
                        None
                    };
                let (reply_tx, reply_rx) = mpsc::channel();
                if ui_tx
                    .send(LibraryIpcRequest {
                        current_path: current_path.clone(),
                        delete_peer_pid,
                        message,
                        initial_image_order_snapshot,
                        respond: reply_tx,
                    })
                    .is_err()
                {
                    return;
                }
                if one_way {
                    continue;
                }
                let Ok(reply) = reply_rx.recv() else {
                    return;
                };
                if let Some(response) = reply {
                    if let LibraryToViewer::RebuildFinished {
                        outcome:
                            crate::domain::ipc_contract::RebuildOutcome::Committed {
                                next: Some(adjacent),
                                ..
                            },
                        ..
                    } = &response
                    {
                        current_path = adjacent.path.clone();
                        cursor = None;
                    }
                    if let LibraryToViewer::Deleted {
                        next_path: Some(path),
                        ..
                    } = &response
                    {
                        current_path = path.clone();
                        cursor = None;
                    }
                    if let LibraryToViewer::Deleted {
                        request_id,
                        next_path,
                        next_book_state,
                        settings_cleanup_error: None,
                        ..
                    } = &response
                        && (next_path.is_none() || next_book_state.is_none())
                    {
                        closing_delete_request = Some(*request_id);
                    }
                    if connection.send_to_viewer(&response).is_err() {
                        return;
                    }
                }
            }
        })
        .context("launch Original IPC server thread")?;
    Ok(())
}

struct NavigationCursor {
    generation: u64,
    revision: u64,
    path: PathBuf,
}

fn resolve_navigation_read(
    published: &NavigationSnapshotReader,
    cursor: &mut Option<NavigationCursor>,
    landed_path: &Path,
    message: &ViewerToLibrary,
) -> Option<LibraryToViewer> {
    let (request_id, move_from, kind) = match message {
        ViewerToLibrary::RequestNextBook {
            request_id,
            source,
            navigation_generation,
        }
        | ViewerToLibrary::RequestPrevBook {
            request_id,
            source,
            navigation_generation,
        } => (
            *request_id,
            Some((
                source,
                *navigation_generation,
                matches!(message, ViewerToLibrary::RequestNextBook { .. }),
            )),
            None,
        ),
        ViewerToLibrary::RequestAdjacentBooks { request_id, kind } => {
            (*request_id, None, Some(*kind))
        }
        _ => return None,
    };
    loop {
        let snapshot = published.read().expect("navigation snapshot lock").clone();
        let revision = snapshot.revision;
        let response = if let Some((source, generation, forward)) = move_from {
            let anchor = cursor
                .as_ref()
                .filter(|cursor| cursor.generation == generation && cursor.revision == revision)
                .map_or(source.as_path(), |cursor| cursor.path.as_path());
            let (prev, next) = snapshot.adjacent_books(anchor);
            match if forward { next } else { prev } {
                Some(path) => {
                    let book = navigation_book(&snapshot, path, &SettingsStore::load());
                    LibraryToViewer::NavigateTo {
                        request_id,
                        revision,
                        path: book.path,
                        book_state: book.book_state,
                    }
                }
                None => LibraryToViewer::NoMoreBooks {
                    request_id,
                    revision,
                },
            }
        } else {
            let kind = kind.expect("adjacent books kind");
            let (prev, next) = if kind == AdjacentBooksKind::DeleteDialog {
                (None, None)
            } else {
                snapshot.adjacent_books(landed_path)
            };
            let settings = (prev.is_some() || next.is_some()).then(SettingsStore::load);
            let make = |path| {
                navigation_book(
                    &snapshot,
                    path,
                    settings.as_ref().expect("neighbor settings"),
                )
            };
            LibraryToViewer::AdjacentBooks {
                request_id,
                kind,
                prev: prev.map(&make),
                next: next.map(make),
            }
        };
        let latest = published.read().expect("navigation snapshot lock");
        if !Arc::ptr_eq(&snapshot, &latest) {
            continue;
        }
        if let Some((_, generation, _)) = move_from
            && let LibraryToViewer::NavigateTo { path, .. } = &response
        {
            *cursor = Some(NavigationCursor {
                generation,
                revision,
                path: path.clone(),
            });
        }
        return Some(response);
    }
}

fn navigation_book(
    snapshot: &NavigationSnapshot,
    path: PathBuf,
    settings: &SettingsStore,
) -> AdjacentBook {
    let favorite = if snapshot
        .favorites
        .contains(&crate::util::path_eq::normalize_path_for_selection(&path))
    {
        ViewerFavoriteState::On
    } else {
        ViewerFavoriteState::Off
    };
    let file_settings = settings.get(book_settings_path(&path).as_path());
    let book_state = crate::infra::ipc::viewer_book_state_from_file_settings(
        favorite,
        snapshot.resume,
        None,
        &file_settings,
    );
    AdjacentBook {
        path,
        book_state,
        page_count: file_settings
            .reading_page_count
            .and_then(|count| u32::try_from(count).ok()),
    }
}

pub struct ViewerIpcWrite {
    pub message: ViewerToLibrary,
    pub written: Option<mpsc::Sender<()>>,
}

pub fn start_viewer_client(
    pipe_name: String,
) -> Result<(
    mpsc::Sender<ViewerIpcWrite>,
    mpsc::Receiver<LibraryToViewer>,
    mpsc::Receiver<bool>,
)> {
    let (send_tx, send_rx) = mpsc::channel::<ViewerIpcWrite>();
    let (reply_tx, reply_rx) = mpsc::channel::<LibraryToViewer>();
    let (connection_tx, connection_rx) = mpsc::channel::<bool>();
    std::thread::Builder::new()
        .name("gpui-viewer-pipe".into())
        .spawn(move || {
            let Ok(mut connection) = IpcClient::connect(&pipe_name, Duration::from_secs(3)) else {
                return;
            };
            if connection_tx.send(true).is_err() {
                return;
            }
            loop {
                let Ok(ViewerIpcWrite {
                    message: request,
                    written,
                }) = send_rx.recv()
                else {
                    return;
                };
                let is_closed = matches!(request, ViewerToLibrary::Closed);
                let is_one_way = matches!(
                    request,
                    ViewerToLibrary::SourceChanged { .. }
                        | ViewerToLibrary::CoverChanged { .. }
                        | ViewerToLibrary::BookNavigationLanded { .. }
                        | ViewerToLibrary::ShowBookDeletedInLibrary { .. }
                        | ViewerToLibrary::Closed
                );
                if connection.send_to_library(&request).is_err() {
                    let _ = connection_tx.send(false);
                    return;
                }
                if let Some(written) = written {
                    let _ = written.send(());
                }
                if is_closed {
                    return;
                }
                if is_one_way {
                    continue;
                }
                match connection.recv_from_library() {
                    Ok(reply) => {
                        if reply_tx.send(reply).is_err() {
                            return;
                        }
                    }
                    Err(_) => {
                        let _ = connection_tx.send(false);
                        return;
                    }
                }
            }
        })
        .context("launch Original IPC client thread")?;
    Ok((send_tx, reply_rx, connection_rx))
}
