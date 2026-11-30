//! Bidirectional named-pipe adapter for the Original IPC contract.
//! The pipe serialization, size limits and security properties remain those of
//! infra::ipc; no second wire protocol is introduced by GPUI.
//!
//! Background threads never touch GPUI widgets or LibraryModel directly.

use std::{path::PathBuf, sync::mpsc, time::Duration};

use crate::{
    domain::ipc_contract::{ImageOrderSnapshot, LibraryToViewer, ViewerToLibrary},
    infra::ipc::{IpcClient, IpcServer},
};
use anyhow::{Context as _, Result};

pub struct LibraryIpcRequest {
    pub current_path: PathBuf,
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
    initial_book: PathBuf,
    ui_tx: mpsc::Sender<LibraryIpcRequest>,
    initial_image_order_snapshot: Option<ImageOrderSnapshot>,
) -> Result<()> {
    std::thread::Builder::new()
        .name("gpui-library-pipe".into())
        .spawn(move || {
            let Ok(mut connection) = server.accept() else {
                return;
            };
            let mut current_path = initial_book;
            let mut launch_image_order_snapshot = initial_image_order_snapshot;
            loop {
                let Ok(message) = connection.recv_from_viewer() else {
                    return;
                };
                if matches!(message, ViewerToLibrary::Closed) {
                    return;
                }
                let one_way = matches!(
                    &message,
                    ViewerToLibrary::SourceChanged { .. }
                        | ViewerToLibrary::CoverChanged { .. }
                        | ViewerToLibrary::BookNavigationLanded { .. },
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
                    if let LibraryToViewer::NavigateTo { path, .. } = &response {
                        current_path = path.clone();
                    }
                    if let LibraryToViewer::Deleted {
                        next_path: Some(path),
                        ..
                    } = &response
                    {
                        current_path = path.clone();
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

pub fn start_viewer_client(
    pipe_name: String,
) -> Result<(
    mpsc::Sender<ViewerToLibrary>,
    mpsc::Receiver<LibraryToViewer>,
    mpsc::Receiver<bool>,
)> {
    let (send_tx, send_rx) = mpsc::channel::<ViewerToLibrary>();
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
                let Some(request) = send_rx.recv().ok() else {
                    return;
                };
                let is_closed = matches!(request, ViewerToLibrary::Closed);
                let is_one_way = matches!(
                    request,
                    ViewerToLibrary::SourceChanged { .. }
                        | ViewerToLibrary::CoverChanged { .. }
                        | ViewerToLibrary::BookNavigationLanded { .. }
                        | ViewerToLibrary::Closed
                );
                if connection.send_to_library(&request).is_err() {
                    let _ = connection_tx.send(false);
                    return;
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
