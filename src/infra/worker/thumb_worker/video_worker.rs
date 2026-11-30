use super::*;

pub(super) async fn video_worker_loop(
    mut rx: tokio::sync::mpsc::UnboundedReceiver<VideoReq>,
    mut background_rx: tokio::sync::mpsc::UnboundedReceiver<VideoReq>,
    context: VideoWorkerContext,
) {
    let VideoWorkerContext {
        shared,
        tx,
        repaint,
        generation,
        thumbnail_sem,
        visible_artifact_ids,
    } = context;
    let mut video_tasks = tokio::task::JoinSet::new();
    let mut background_open = true;
    loop {
        let req = match tokio::select! {
            biased;
            req = rx.recv() => VideoLoopEvent::VisibleRequest(req),
            req = background_rx.recv(), if background_open => VideoLoopEvent::BackgroundRequest(req),
            joined = video_tasks.join_next(), if !video_tasks.is_empty() => {
                VideoLoopEvent::TaskFinished(joined)
            }
        } {
            VideoLoopEvent::TaskFinished(Some(Err(error))) => {
                tracing::error!("video task join failed: {error}");
                continue;
            }
            VideoLoopEvent::TaskFinished(_) => continue,
            VideoLoopEvent::VisibleRequest(Some(req))
            | VideoLoopEvent::BackgroundRequest(Some(req)) => req,
            VideoLoopEvent::VisibleRequest(None) => break,
            VideoLoopEvent::BackgroundRequest(None) => {
                background_open = false;
                continue;
            }
        };

        let (task, task_gen, origin, _pending) = match req {
            VideoReq::Task(task, task_gen, origin) => (
                task,
                task_gen,
                origin,
                PendingRequestGuard::new(Arc::clone(&shared.lanes), ThumbnailLane::Video, origin),
            ),
            VideoReq::ClearCache => {
                shared.lanes.reset_transient();
                shared.mem_cache.clear();
                shared.clear_video_in_flight();
                tracing::debug!("video memory cache cleared");
                continue;
            }
            VideoReq::RemoveCache(id) => {
                shared.lanes.reset_transient();
                let removed = shared.mem_cache.remove_by_book_id(&id);
                shared.remove_video_in_flight_by_book_id(&id);
                tracing::debug!(id = %id.0.to_hex(), removed, "video cache removed");
                continue;
            }
            VideoReq::Shutdown => {
                shared.lanes.reset_transient();
                break;
            }
        };
        if task_gen != generation.load(Ordering::Relaxed) {
            continue;
        }
        let task_artifact_generation = shared.artifact_generation.load(Ordering::Relaxed);
        match lookup_video_cache(
            &task,
            &shared,
            &generation,
            task_gen,
            task_artifact_generation,
            origin,
        ) {
            VideoWorkResult::Ready { ready, .. } => {
                if shared.artifact_generation.load(Ordering::Relaxed) != task_artifact_generation {
                    continue;
                }
                handle_video_result(
                    task,
                    Ok(VideoWorkResult::Ready { ready, webp: None }),
                    VideoResultContext {
                        task_gen,
                        task_artifact_generation,
                        shared: &shared,
                        generation: &generation,
                        tx: &tx,
                        repaint: &repaint,
                        origin,
                        visible_artifact_ids: &visible_artifact_ids,
                    },
                );
                continue;
            }
            VideoWorkResult::Stale => {
                if shared.artifact_generation.load(Ordering::Relaxed) != task_artifact_generation {
                    continue;
                }
                send_video_stale(
                    &task,
                    task_gen,
                    &tx,
                    &repaint,
                    &visible_artifact_ids,
                    origin,
                );
                continue;
            }
            VideoWorkResult::FailedPermanent(_) => {
                if shared.artifact_generation.load(Ordering::Relaxed) != task_artifact_generation {
                    continue;
                }
                emit_video_permanent_failure(
                    &shared,
                    &task,
                    task_gen,
                    &tx,
                    &repaint,
                    &visible_artifact_ids,
                    origin,
                );
                continue;
            }
            VideoWorkResult::Failed => {}
        }
        if shared.artifact_generation.load(Ordering::Relaxed) != task_artifact_generation {
            continue;
        }
        tracing::debug!(
            id = %task.book_id.0.to_hex(),
            path = %task.path.display(),
            "video lane enqueue"
        );
        let Some(flight) = shared.begin_video_task(&task) else {
            tracing::trace!(id = %task.book_id.0.to_hex(), "duplicate video thumb task skipped");
            continue;
        };
        let Some((permit, video_running)) = acquire_thumbnail_permit(
            Arc::clone(&thumbnail_sem),
            Arc::clone(&shared.lanes),
            ThumbnailLane::Video,
            None,
            false,
            origin,
        )
        .await
        else {
            tracing::error!("thumbnail semaphore closed");
            drop(flight);
            break;
        };
        let shared_for_task = Arc::clone(&shared);
        let tx_for_task = tx.clone();
        let repaint_for_task = repaint.clone();
        let generation_for_task = Arc::clone(&generation);
        let visible_artifact_ids_for_task = Arc::clone(&visible_artifact_ids);
        let shared_for_decode = Arc::clone(&shared);
        video_tasks.spawn(async move {
            let task_for_blocking = task.clone();
            let generation_for_blocking = Arc::clone(&generation_for_task);
            let shared_for_blocking = Arc::clone(&shared_for_decode);
            tracing::debug!(
                id = %task.book_id.0.to_hex(),
                path = %task.path.display(),
                "video decode start"
            );
            let result = tokio::task::spawn_blocking(move || {
                process_video_thumb(
                    task_for_blocking,
                    &generation_for_blocking,
                    task_gen,
                    &shared_for_blocking,
                    task_artifact_generation,
                )
            })
            .await;
            handle_video_result(
                task,
                result.map_err(|error| error.to_string()),
                VideoResultContext {
                    task_gen,
                    task_artifact_generation,
                    shared: &shared_for_task,
                    generation: &generation_for_task,
                    tx: &tx_for_task,
                    repaint: &repaint_for_task,
                    origin,
                    visible_artifact_ids: &visible_artifact_ids_for_task,
                },
            );
            drop(permit);
            drop(video_running);
            drop(flight);
        });
    }

    while let Some(joined) = video_tasks.join_next().await {
        if let Err(error) = joined {
            tracing::error!("video task join failed during shutdown: {error}");
        }
    }
}
