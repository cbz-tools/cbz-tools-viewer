use super::*;

struct WorkerRuntimeContext {
    req_rx: tokio::sync::mpsc::UnboundedReceiver<WorkerReq>,
    video_req_rx: tokio::sync::mpsc::UnboundedReceiver<VideoReq>,
    video_background_req_rx: tokio::sync::mpsc::UnboundedReceiver<VideoReq>,
    resp_tx: ThumbResultSender,
    repaint: RepaintNotifier,
    generation: Arc<AtomicU64>,
    display_mailbox: Arc<DisplayThumbMailbox>,
    visible_artifact_ids: Arc<Mutex<HashSet<BookId>>>,
    base_goal: usize,
}

fn initialize_worker(
    context: WorkerMainContext,
) -> Option<(WorkerRuntimeContext, Arc<WorkerShared>)> {
    let WorkerMainContext {
        req_rx,
        video_req_rx,
        video_background_req_rx,
        req_tx,
        resp_tx,
        repaint,
        generation,
        artifact_generation,
        book_artifact_generations,
        thumbnail_generations,
        artifact_failure_cache,
        mem_cache,
        in_flight,
        artifact_gate,
        lanes,
        display_mailbox,
        visible_artifact_ids,
        base_goal,
    } = context;

    let disk_cache = match DiskCache::open(DiskCache::default_root())
        .or_else(|_| DiskCache::open(std::env::temp_dir().join("cbz-thumbs")))
    {
        Ok(cache) => cache,
        Err(e) => {
            tracing::error!("disk cache open failed; thumb worker disabled: {e}");
            return None;
        }
    };

    let disk_cache = Arc::new(disk_cache);
    let page_map_cache = match PageMapDiskCache::open(PageMapDiskCache::default_root()).or_else(
        |_| {
            PageMapDiskCache::open(
                std::env::temp_dir()
                    .join(crate::app_identity::app_data_dir())
                    .join("page_maps"),
            )
        },
    ) {
        Ok(cache) => Some(Arc::new(cache)),
        Err(e) => {
            tracing::warn!(
                "page map cache open failed; continuing thumb worker in thumbnail-only mode: {e}"
            );
            None
        }
    };
    let page_map_status_notifier = {
        let resp_tx = resp_tx.clone();
        let repaint = repaint.clone();
        let visible_artifact_ids = Arc::clone(&visible_artifact_ids);
        Arc::new(move |status: PageMapStatus| {
            let visible = background_artifact_is_visible(&visible_artifact_ids, &status.book_id);
            let _ = resp_tx.send(WorkerMsg::PageMapStatus(status));
            if visible {
                repaint.request_repaint();
            }
        })
    };
    let page_map_coordinator = Arc::new(PageMapCoordinator::new(
        Arc::clone(&generation),
        Arc::clone(&artifact_generation),
        Arc::clone(&artifact_gate),
        artifact_failure_cache.as_ref().map(Arc::clone),
        Arc::clone(&book_artifact_generations),
        Some(page_map_status_notifier),
    ));
    let shared = Arc::new(WorkerShared {
        mem_cache,
        disk_cache: Arc::clone(&disk_cache),
        page_map_cache,
        artifact_failure_cache,
        page_map_coordinator,
        artifact_generation: Arc::clone(&artifact_generation),
        book_artifact_generations: Arc::clone(&book_artifact_generations),
        thumbnail_generations,
        artifact_gate: Arc::clone(&artifact_gate),
        lanes: Arc::clone(&lanes),
        next_flight_id: AtomicU64::new(0),
        in_flight,
        video_in_flight: Arc::new(Mutex::new(HashSet::new())),
        pruned_revisions: Arc::new(Mutex::new(HashSet::new())),
        req_tx,
    });

    Some((
        WorkerRuntimeContext {
            req_rx,
            video_req_rx,
            video_background_req_rx,
            resp_tx,
            repaint,
            generation,
            display_mailbox,
            visible_artifact_ids,
            base_goal,
        },
        shared,
    ))
}
pub(super) fn worker_main(context: WorkerMainContext) {
    let Some((runtime, shared)) = initialize_worker(context) else {
        return;
    };
    let WorkerRuntimeContext {
        req_rx,
        video_req_rx,
        video_background_req_rx,
        resp_tx,
        repaint,
        generation,
        display_mailbox,
        visible_artifact_ids,
        base_goal,
    } = runtime;
    let max_blocking = (base_goal * 4).max(32);
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(max_blocking)
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            tracing::error!("thumb worker runtime init failed: {e}");
            return;
        }
    };

    rt.block_on(async move {
        // Image/Video が共有する Global thumbnail permit budget。
        let thumbnail_sem = Arc::new(Semaphore::new(base_goal));
        // 表示要求に追従する旧世代掃除は 1 本に絞り、並列 I/O を増やさない。
        let prune_sem = Arc::new(Semaphore::new(1));

        tracing::info!(
            base_goal,
            max_blocking,
            normal_timeout_s = NORMAL_TIMEOUT.as_secs(),
            "thumb-worker started"
        );

        // ── 通常キュー処理ループ ─────────────────────────────────────────────
        // timeout では task を再起動せず、進行中の処理は背景継続に任せる。
        let normal_loop = tokio::spawn(run_normal_worker_loop(
            req_rx,
            NormalWorkerLoopContext {
                shared: Arc::clone(&shared),
                resp_tx: resp_tx.clone(),
                repaint: repaint.clone(),
                thumbnail_sem: Arc::clone(&thumbnail_sem),
                prune_sem: Arc::clone(&prune_sem),
                generation: Arc::clone(&generation),
                display_mailbox: Arc::clone(&display_mailbox),
                visible_artifact_ids: Arc::clone(&visible_artifact_ids),
            },
        ));
        let video_loop = tokio::spawn({
            let shared = Arc::clone(&shared);
            let tx = resp_tx.clone();
            let repaint = repaint.clone();
            let generation = Arc::clone(&generation);
            let thumbnail_sem = Arc::clone(&thumbnail_sem);
            let visible_artifact_ids = Arc::clone(&visible_artifact_ids);
            async move {
                video_worker_loop(
                    video_req_rx,
                    video_background_req_rx,
                    VideoWorkerContext {
                        shared,
                        tx,
                        repaint,
                        generation,
                        thumbnail_sem,
                        visible_artifact_ids: Arc::clone(&visible_artifact_ids),
                    },
                )
                .await;
            }
        });

        let display_loop = tokio::spawn({
            let shared = Arc::clone(&shared);
            let tx = resp_tx.clone();
            let repaint = repaint.clone();
            let generation = Arc::clone(&generation);
            let thumbnail_sem = Arc::clone(&thumbnail_sem);
            let display_mailbox = Arc::clone(&display_mailbox);
            let visible_artifact_ids = Arc::clone(&visible_artifact_ids);
            async move {
                display_worker_loop(
                    display_mailbox,
                    shared,
                    tx,
                    repaint,
                    generation,
                    thumbnail_sem,
                    visible_artifact_ids,
                )
                .await;
            }
        });

        let _ = tokio::join!(normal_loop, video_loop, display_loop);
    });
}

struct NormalWorkerLoopContext {
    shared: Arc<WorkerShared>,
    resp_tx: ThumbResultSender,
    repaint: RepaintNotifier,
    thumbnail_sem: Arc<Semaphore>,
    prune_sem: Arc<Semaphore>,
    generation: Arc<AtomicU64>,
    display_mailbox: Arc<DisplayThumbMailbox>,
    visible_artifact_ids: Arc<Mutex<HashSet<BookId>>>,
}

async fn run_normal_worker_loop(
    mut req_rx: tokio::sync::mpsc::UnboundedReceiver<WorkerReq>,
    context: NormalWorkerLoopContext,
) {
    let NormalWorkerLoopContext {
        shared,
        resp_tx,
        repaint,
        thumbnail_sem,
        prune_sem,
        generation,
        display_mailbox,
        visible_artifact_ids,
    } = context;
    while let Some(req) = req_rx.recv().await {
        match req {
            WorkerReq::ClearPending => {
                // ThumbWorker cleared the display mailbox synchronously
                // before sending this command. Do not clear again here:
                // a new-generation visible request may already have been
                // reconciled while this command waited in the normal lane.
                shared.lanes.reset_transient();
                shared.clear_video_in_flight();
                shared.page_map_coordinator.clear_all();
                continue;
            }
            WorkerReq::ClearCaches {
                retired_artifact_generation,
            } => {
                // The public API already cleared obsolete display work;
                // preserve any requests submitted for the new generation.
                shared.lanes.reset_transient();
                shared.mem_cache.clear();
                shared.clear_video_in_flight();
                {
                    let _gate = shared.artifact_gate.write();
                    shared.remove_pruned_revisions_by_artifact_generation(
                        retired_artifact_generation,
                    );
                }
                shared.page_map_coordinator.clear_all();
                continue;
            }
            WorkerReq::RemoveArchiveCache {
                id,
                retired_book_artifact_generation,
            } => {
                shared.lanes.reset_transient();
                let removed = {
                    let _gate = shared.artifact_gate.write();
                    let removed = shared.mem_cache.remove_by_book_id(&id);
                    shared.remove_video_in_flight_by_book_id(&id);
                    shared
                        .remove_pruned_revisions_by_book_id(&id, retired_book_artifact_generation);
                    shared.page_map_coordinator.remove_by_book_id(&id);
                    removed
                };
                tracing::debug!(
                    id = %id.0.to_hex(),
                    removed,
                    "thumb worker: remove archive cache"
                );
                continue;
            }
            WorkerReq::RemoveVideoCache {
                id,
                retired_book_artifact_generation,
            } => {
                shared.lanes.reset_transient();
                let removed = {
                    let _gate = shared.artifact_gate.write();
                    let removed = shared.mem_cache.remove_by_book_id(&id);
                    shared.remove_video_in_flight_by_book_id(&id);
                    shared
                        .remove_pruned_revisions_by_book_id(&id, retired_book_artifact_generation);
                    removed
                };
                tracing::debug!(
                    id = %id.0.to_hex(),
                    removed,
                    "thumb worker: remove video cache"
                );
                continue;
            }
            WorkerReq::PruneObsoleteArtifacts {
                id,
                source_path,
                source_revision,
                task_artifact_generation,
                task_book_artifact_generation,
            } => {
                let shared = Arc::clone(&shared);
                let prune_sem = Arc::clone(&prune_sem);
                let retry_key = ArtifactPruneKey {
                    book_id: id.clone(),
                    source_revision: source_revision.clone(),
                    artifact_generation: task_artifact_generation,
                    book_artifact_generation: task_book_artifact_generation,
                };
                tokio::spawn(async move {
                    let Ok(_permit) = prune_sem.acquire_owned().await else {
                        shared.retry_pruned_revision(&retry_key);
                        return;
                    };
                    let retry_shared = Arc::clone(&shared);
                    let completed = tokio::task::spawn_blocking(move || {
                        shared.prune_obsolete_artifacts(
                            &id,
                            source_path.as_ref(),
                            &source_revision,
                            task_artifact_generation,
                            task_book_artifact_generation,
                        )
                    })
                    .await
                    .unwrap_or(false);
                    if !completed || !retry_shared.is_pruned_revision_current(&retry_key) {
                        retry_shared.retry_pruned_revision(&retry_key);
                    }
                });
                continue;
            }
            WorkerReq::PruneVideoObsoleteArtifacts {
                id,
                source_path,
                source_revision,
                task_artifact_generation,
                task_book_artifact_generation,
            } => {
                let shared = Arc::clone(&shared);
                let prune_sem = Arc::clone(&prune_sem);
                let retry_key = ArtifactPruneKey {
                    book_id: id.clone(),
                    source_revision: source_revision.clone(),
                    artifact_generation: task_artifact_generation,
                    book_artifact_generation: task_book_artifact_generation,
                };
                tokio::spawn(async move {
                    let Ok(_permit) = prune_sem.acquire_owned().await else {
                        shared.retry_pruned_revision(&retry_key);
                        return;
                    };
                    let retry_shared = Arc::clone(&shared);
                    let completed = tokio::task::spawn_blocking(move || {
                        shared.prune_video_obsolete_artifacts(
                            &id,
                            source_path.as_ref(),
                            &source_revision,
                            task_artifact_generation,
                            task_book_artifact_generation,
                        )
                    })
                    .await
                    .unwrap_or(false);
                    if !completed || !retry_shared.is_pruned_revision_current(&retry_key) {
                        retry_shared.retry_pruned_revision(&retry_key);
                    }
                });
                continue;
            }
            WorkerReq::Shutdown => {
                display_mailbox.close();
                shared.lanes.reset_transient();
                break;
            }
            WorkerReq::PageMapOnly(task, task_gen) => {
                if task_gen != generation.load(Ordering::Relaxed) {
                    continue;
                }
                let shared = Arc::clone(&shared);
                let generation = Arc::clone(&generation);
                let prune_sem = Arc::clone(&prune_sem);
                tokio::spawn(async move {
                    let Ok(permit) = prune_sem.acquire_owned().await else {
                        return;
                    };
                    let deferred = tokio::task::spawn_blocking(move || {
                        page_map_cache_miss_deferred_for_task(&task, &shared, &generation, task_gen)
                    })
                    .await;
                    drop(permit);
                    if let Ok(Some(deferred)) = deferred {
                        deferred.execute().await;
                    }
                });
            }
            WorkerReq::Task(task, task_gen, origin) => {
                let _pending = PendingRequestGuard::new(
                    Arc::clone(&shared.lanes),
                    ThumbnailLane::Image,
                    origin,
                );
                if task_gen != generation.load(Ordering::Relaxed) {
                    continue;
                }
                let Some((permit, image_running)) = acquire_thumbnail_permit(
                    Arc::clone(&thumbnail_sem),
                    Arc::clone(&shared.lanes),
                    ThumbnailLane::Image,
                    Some(Arc::clone(&display_mailbox)),
                    false,
                    origin,
                )
                .await
                else {
                    tracing::error!("thumbnail semaphore closed");
                    break;
                };
                let Some(flight) = shared.begin_task(&task, task_gen) else {
                    drop(permit);
                    drop(image_running);
                    tracing::debug!(
                        id = %task.book_id.0.to_hex(),
                        width = task.target_width,
                        "duplicate thumb task skipped"
                    );
                    continue;
                };
                let tx = resp_tx.clone();
                let repaint = repaint.clone();
                let generation = Arc::clone(&generation);
                let visible_artifact_ids_for_task = Arc::clone(&visible_artifact_ids);
                tokio::spawn({
                    let shared = Arc::clone(&shared);
                    async move {
                        run_thumb_task(
                            task,
                            ThumbTaskRuntime {
                                shared,
                                tx,
                                repaint,
                                generation,
                                origin,
                                visible_artifact_ids: visible_artifact_ids_for_task,
                            },
                            permit,
                            Some(NORMAL_TIMEOUT),
                            "normal",
                            task_gen,
                            flight,
                        )
                        .await;
                        drop(image_running);
                    }
                });
            }
        }
    }
}
async fn display_worker_loop(
    display_mailbox: Arc<DisplayThumbMailbox>,
    shared: Arc<WorkerShared>,
    resp_tx: ThumbResultSender,
    repaint: RepaintNotifier,
    generation: Arc<AtomicU64>,
    thumbnail_sem: Arc<Semaphore>,
    visible_artifact_ids: Arc<Mutex<HashSet<BookId>>>,
) {
    let display_result_pending = Arc::clone(&resp_tx.display_result_pending);
    loop {
        let notified = display_mailbox.wake.notified();
        if !display_mailbox.has_pending() {
            if display_mailbox.is_closed() {
                return;
            }
            notified.await;
            continue;
        }

        let Some((permit, image_running)) = acquire_thumbnail_permit(
            Arc::clone(&thumbnail_sem),
            Arc::clone(&shared.lanes),
            ThumbnailLane::Image,
            Some(Arc::clone(&display_mailbox)),
            true,
            RequestOrigin::Visible,
        )
        .await
        else {
            if display_mailbox.is_closed() {
                return;
            }
            continue;
        };

        let Some((task, task_gen)) = display_mailbox.take_next() else {
            drop(permit);
            drop(image_running);
            continue;
        };
        let request_key = ThumbTaskKey::from_task(&task, task_gen);
        if display_mailbox.dispatch_is_suppressed(&request_key)
            || display_result_pending
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .contains(&request_key)
        {
            display_mailbox.finish_dispatch(&request_key);
            drop(permit);
            drop(image_running);
            continue;
        }
        if display_mailbox.is_closed() {
            display_mailbox.finish_dispatch(&request_key);
            drop(permit);
            drop(image_running);
            continue;
        }
        if task_gen != generation.load(Ordering::Relaxed)
            || !shared.is_book_artifact_current(&task.book_id, task.book_artifact_generation)
            || !shared.is_thumbnail_current(&task.book_id, task.thumbnail_generation)
        {
            notify_display_stale(
                &task,
                task_gen,
                true,
                &resp_tx,
                &repaint,
                &visible_artifact_ids,
            );
            display_mailbox.finish_dispatch(&request_key);
            drop(permit);
            drop(image_running);
            continue;
        }
        let Some(flight) = shared.begin_task(&task, task_gen) else {
            display_mailbox.finish_dispatch(&request_key);
            drop(permit);
            drop(image_running);
            tracing::debug!(
                id = %task.book_id.0.to_hex(),
                width = task.target_width,
                "display thumb duplicate task skipped"
            );
            continue;
        };
        let result_already_pending = display_result_pending
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .contains(&request_key);
        let dispatch_was_suppressed = display_mailbox.finish_dispatch(&request_key);
        if result_already_pending || dispatch_was_suppressed {
            drop(flight);
            drop(permit);
            drop(image_running);
            continue;
        }
        let tx = resp_tx.clone();
        let repaint = repaint.clone();
        let generation = Arc::clone(&generation);
        let visible_artifact_ids_for_task = Arc::clone(&visible_artifact_ids);
        tokio::spawn({
            let shared = Arc::clone(&shared);
            async move {
                run_thumb_task(
                    task,
                    ThumbTaskRuntime {
                        shared,
                        tx,
                        repaint,
                        generation,
                        origin: RequestOrigin::Visible,
                        visible_artifact_ids: visible_artifact_ids_for_task,
                    },
                    permit,
                    Some(NORMAL_TIMEOUT),
                    "display",
                    task_gen,
                    flight,
                )
                .await;
                drop(image_running);
            }
        });
    }
}

// ── タスク実行（normal / slow 共通）──────────────────────────────────────────

/// permit を保持したまま decode/resize を進め、結果は UI へ先に送る。
/// normal は timeout で離脱しても背景継続し、slow は完了または実エラーまで待つ。
async fn run_thumb_task(
    task: ThumbTask,
    runtime: ThumbTaskRuntime,
    permit: tokio::sync::OwnedSemaphorePermit,
    timeout: Option<Duration>,
    label: &'static str,
    task_gen: u64,
    flight: TaskFlightGuard,
) {
    let file_size_mb = std::fs::metadata(&task.path)
        .map(|m| m.len() / 1_048_576)
        .unwrap_or(0);
    let path_disp = task.path.display().to_string();
    let task_for_blocking = task.clone();
    let generation_for_blocking = Arc::clone(&runtime.generation);
    let shared_for_blocking = Arc::clone(&runtime.shared);
    let handle = tokio::task::spawn_blocking(move || {
        process_thumb::process_thumb(
            task_for_blocking,
            &shared_for_blocking,
            &generation_for_blocking,
            task_gen,
            runtime.origin,
        )
    });

    let (done_tx, done_rx) = oneshot::channel::<()>();
    let tx_for_watch = runtime.tx.clone();
    let repaint_for_watch = runtime.repaint.clone();
    let generation_for_watch = Arc::clone(&runtime.generation);
    let path_disp_for_watch = path_disp.clone();
    tokio::spawn(async move {
        let join_result = handle.await;
        let mut flight = Some(flight);
        match join_result {
            Ok((msg, deferred)) => {
                handle_thumb_result(
                    task,
                    msg,
                    deferred,
                    ThumbTaskResultContext {
                        shared: Arc::clone(&runtime.shared),
                        task_gen,
                        tx: tx_for_watch,
                        repaint: repaint_for_watch,
                        generation: generation_for_watch,
                        origin: runtime.origin,
                        display: label == "display",
                        visible_artifact_ids: Arc::clone(&runtime.visible_artifact_ids),
                    },
                    &mut flight,
                )
                .await;
            }
            Err(join_err) => {
                tracing::error!(path = %path_disp_for_watch, "spawn_blocking panic: {join_err}");
                if task_gen == runtime.generation.load(Ordering::Relaxed)
                    && runtime
                        .shared
                        .is_book_artifact_current(&task.book_id, task.book_artifact_generation)
                    && runtime
                        .shared
                        .is_thumbnail_current(&task.book_id, task.thumbnail_generation)
                    && thumb_task_file_snapshot_matches(&task)
                {
                    let currently_visible = background_artifact_is_visible(
                        &runtime.visible_artifact_ids,
                        &task.book_id,
                    );
                    let should_notify = runtime.origin.is_visible() || currently_visible;
                    let should_repaint = label == "display" || currently_visible;
                    if should_notify {
                        let _ = runtime.tx.send(WorkerMsg::FailedWithRevision {
                            book_id: task.book_id.clone(),
                            task_generation: task_gen,
                            expected_size: task.expected_size,
                            expected_modified: task.expected_modified,
                            book_artifact_generation: task.book_artifact_generation,
                            thumbnail_generation: task.thumbnail_generation,
                            request_key: Some(ThumbTaskKey::from_task(&task, task_gen)),
                        });
                    }
                    if should_repaint {
                        runtime.repaint.request_repaint();
                    }
                } else if task_gen != runtime.generation.load(Ordering::Relaxed)
                    || !runtime
                        .shared
                        .is_book_artifact_current(&task.book_id, task.book_artifact_generation)
                    || !runtime
                        .shared
                        .is_thumbnail_current(&task.book_id, task.thumbnail_generation)
                    || !thumb_task_file_snapshot_matches(&task)
                {
                    notify_display_stale(
                        &task,
                        task_gen,
                        label == "display",
                        &runtime.tx,
                        &runtime.repaint,
                        &runtime.visible_artifact_ids,
                    );
                }
            }
        }
        drop(flight);
        let _ = done_tx.send(());
    });

    if let Some(timeout) = timeout {
        match tokio::time::timeout(timeout, done_rx).await {
            Ok(_) => {}
            Err(_) => {
                tracing::warn!(
                    path = %path_disp,
                    size_mb = file_size_mb,
                    "normal-slot timeout; processing continues in background"
                );
            }
        }
    } else {
        let _ = done_rx.await;
    }
    drop(permit);
}

async fn handle_thumb_result(
    task: ThumbTask,
    msg: WorkerMsg,
    mut deferred: Option<DeferredCache>,
    runtime: ThumbTaskResultContext,
    flight: &mut Option<TaskFlightGuard>,
) {
    if runtime.task_gen != runtime.generation.load(Ordering::Relaxed) {
        notify_display_stale(
            &task,
            runtime.task_gen,
            runtime.display,
            &runtime.tx,
            &runtime.repaint,
            &runtime.visible_artifact_ids,
        );
        drop(flight.take());
        return;
    }
    if !runtime
        .shared
        .is_book_artifact_current(&task.book_id, task.book_artifact_generation)
    {
        notify_display_stale(
            &task,
            runtime.task_gen,
            runtime.display,
            &runtime.tx,
            &runtime.repaint,
            &runtime.visible_artifact_ids,
        );
        drop(flight.take());
        return;
    }
    if let Some(cache) = deferred.as_mut()
        && let Some(thumb) = cache.thumb.as_mut()
    {
        thumb.thumbnail_generations = Some(Arc::clone(&runtime.shared.thumbnail_generations));
        thumb.thumbnail_generation = task.thumbnail_generation;
    }
    if !runtime
        .shared
        .is_thumbnail_current(&task.book_id, task.thumbnail_generation)
    {
        if let Some(cache) = deferred {
            tokio::spawn(async move {
                cache.execute().await;
            });
        }
        notify_display_stale(
            &task,
            runtime.task_gen,
            runtime.display,
            &runtime.tx,
            &runtime.repaint,
            &runtime.visible_artifact_ids,
        );
        drop(flight.take());
        return;
    }
    let currently_visible =
        background_artifact_is_visible(&runtime.visible_artifact_ids, &task.book_id);
    let should_notify = runtime.origin.is_visible() || currently_visible;
    match msg {
        WorkerMsg::Ready(ready) => {
            clear_thumbnail_failure(&runtime.shared, &task);
            if currently_visible && !runtime.origin.is_visible() {
                let _gate = runtime.shared.artifact_gate.read();
                if runtime
                    .shared
                    .is_book_artifact_current(&task.book_id, task.book_artifact_generation)
                    && runtime
                        .shared
                        .is_thumbnail_current(&task.book_id, task.thumbnail_generation)
                {
                    runtime.shared.mem_cache.put(
                        task.book_id.clone(),
                        task.target_width,
                        Thumbnail {
                            width: ready.width,
                            height: ready.height,
                            pixels: Arc::clone(&ready.pixels),
                        },
                    );
                }
            }
            if should_notify {
                let _ = runtime.tx.send(WorkerMsg::ReadyWithGeneration {
                    ready,
                    task_generation: runtime.task_gen,
                    request_key: ThumbTaskKey::from_task(&task, runtime.task_gen),
                });
            } else if ready.generated {
                let _ = runtime.tx.send(WorkerMsg::ThumbnailGenerated {
                    book_id: ready.book_id,
                    task_generation: runtime.task_gen,
                    book_artifact_generation: ready.book_artifact_generation,
                    thumbnail_generation: ready.thumbnail_generation,
                    expected_size: ready.expected_size,
                    expected_modified: ready.expected_modified,
                    request_key: ThumbTaskKey::from_task(&task, runtime.task_gen),
                });
            }
            if runtime.display || currently_visible {
                runtime.repaint.request_repaint();
            }
            // UI を先に返し、WebP 保存は後段で実行する。
            if let Some(dc) = deferred {
                tokio::spawn(async move {
                    dc.execute().await;
                });
            }
        }
        WorkerMsg::ThumbnailGenerated { .. } => unreachable!(),
        WorkerMsg::ReadyWithGeneration { .. } => unreachable!(),
        WorkerMsg::Stale(_) => {
            if runtime.display || (runtime.origin == RequestOrigin::Background && currently_visible)
            {
                // This branch is a source-revision change (generation changes
                // were handled above). The terminal key is sent while the flight
                // is still owned, so UI reconciliation cannot reopen a duplicate
                // in the send/release gap. The UI requeues only after processing
                // this terminal; it suppresses the key if its source snapshot has
                // already advanced.
                notify_display_stale(
                    &task,
                    runtime.task_gen,
                    runtime.display,
                    &runtime.tx,
                    &runtime.repaint,
                    &runtime.visible_artifact_ids,
                );
                drop(flight.take());
            }
            // 通常・背景の古い結果は UI に流さない。差分 scan 側の再要求に任せる。
        }
        WorkerMsg::VideoReady(_) => unreachable!(),
        WorkerMsg::DisplayStale { .. } => unreachable!(),
        WorkerMsg::VideoPreviewReady(_)
        | WorkerMsg::VideoPreviewFailed(_)
        | WorkerMsg::VideoPreviewStale(_)
        | WorkerMsg::AnimatedPreviewReady(_)
        | WorkerMsg::AnimatedPreviewFailed(_)
        | WorkerMsg::AnimatedPreviewStale(_)
        | WorkerMsg::AnimatedPreviewUnavailable(_)
        | WorkerMsg::StaticPreviewReady(_)
        | WorkerMsg::StaticPreviewFailed(_)
        | WorkerMsg::StaticPreviewStale(_) => unreachable!(),
        WorkerMsg::VideoStale { .. } => unreachable!(),
        WorkerMsg::PageMapStatus(_) => {
            // Page Map 状態は後段の coordinator から直接 UI へ通知される。
        }
        WorkerMsg::Failed(id) => {
            debug_assert_eq!(id, task.book_id);
            if thumb_task_file_snapshot_matches(&task) {
                tracing::warn!(path = %task.path.display(), "thumb task failed");
                if should_notify {
                    let _ = runtime.tx.send(WorkerMsg::FailedWithRevision {
                        book_id: task.book_id.clone(),
                        task_generation: runtime.task_gen,
                        expected_size: task.expected_size,
                        expected_modified: task.expected_modified,
                        book_artifact_generation: task.book_artifact_generation,
                        thumbnail_generation: task.thumbnail_generation,
                        request_key: Some(ThumbTaskKey::from_task(&task, runtime.task_gen)),
                    });
                }
                if runtime.display || currently_visible {
                    runtime.repaint.request_repaint();
                }
            } else if runtime.display || currently_visible {
                notify_display_stale(
                    &task,
                    runtime.task_gen,
                    runtime.display,
                    &runtime.tx,
                    &runtime.repaint,
                    &runtime.visible_artifact_ids,
                );
            }
        }
        WorkerMsg::FailedPermanent(id) => {
            debug_assert_eq!(id, task.book_id);
            if thumb_task_file_snapshot_matches(&task) {
                tracing::info!(path = %task.path.display(), "thumb task permanent failed");
                mark_thumbnail_failure(&runtime.shared, &task);
                if should_notify {
                    let _ = runtime.tx.send(WorkerMsg::FailedPermanentWithRevision {
                        book_id: task.book_id.clone(),
                        task_generation: runtime.task_gen,
                        expected_size: task.expected_size,
                        expected_modified: task.expected_modified,
                        book_artifact_generation: task.book_artifact_generation,
                        thumbnail_generation: task.thumbnail_generation,
                        request_key: Some(ThumbTaskKey::from_task(&task, runtime.task_gen)),
                    });
                }
                if runtime.display || currently_visible {
                    runtime.repaint.request_repaint();
                }
            } else if runtime.display || currently_visible {
                notify_display_stale(
                    &task,
                    runtime.task_gen,
                    runtime.display,
                    &runtime.tx,
                    &runtime.repaint,
                    &runtime.visible_artifact_ids,
                );
            }
        }
        WorkerMsg::FailedWithRevision { .. } | WorkerMsg::FailedPermanentWithRevision { .. } => {
            unreachable!()
        }
    }
}

fn notify_display_stale(
    task: &ThumbTask,
    task_generation: u64,
    display: bool,
    tx: &ThumbResultSender,
    repaint: &RepaintNotifier,
    visible_artifact_ids: &Arc<Mutex<HashSet<BookId>>>,
) {
    let currently_visible = background_artifact_is_visible(visible_artifact_ids, &task.book_id);
    if !display && !currently_visible {
        return;
    }
    let _ = tx.send(WorkerMsg::DisplayStale {
        book_id: task.book_id.clone(),
        path: Arc::clone(&task.path),
        cover_setting: task.cover_setting,
        expected_size: task.expected_size,
        expected_modified: task.expected_modified,
        target_width: task.target_width,
        bypass_cache: task.bypass_cache,
        task_generation,
        book_artifact_generation: task.book_artifact_generation,
        thumbnail_generation: task.thumbnail_generation,
        source_revision_matches: thumb_task_file_snapshot_matches(task),
    });
    repaint.request_repaint();
}

struct ThumbTaskRuntime {
    shared: Arc<WorkerShared>,
    tx: ThumbResultSender,
    repaint: RepaintNotifier,
    generation: Arc<AtomicU64>,
    origin: RequestOrigin,
    visible_artifact_ids: Arc<Mutex<HashSet<BookId>>>,
}

struct ThumbTaskResultContext {
    shared: Arc<WorkerShared>,
    task_gen: u64,
    tx: ThumbResultSender,
    repaint: RepaintNotifier,
    generation: Arc<AtomicU64>,
    origin: RequestOrigin,
    display: bool,
    visible_artifact_ids: Arc<Mutex<HashSet<BookId>>>,
}

fn mark_thumbnail_failure(shared: &WorkerShared, task: &ThumbTask) {
    let _gate = shared.artifact_gate.read();
    if !shared.is_book_artifact_current(&task.book_id, task.book_artifact_generation)
        || !shared.is_thumbnail_current(&task.book_id, task.thumbnail_generation)
        || !thumb_task_file_snapshot_matches(task)
    {
        return;
    }
    let revision = SourceRevision::from_file_state(task.expected_size, task.expected_modified);
    if let Some(cache) = shared.artifact_failure_cache.as_ref() {
        match cache.mark_failure_for_revision(&task.book_id, &revision, ArtifactKind::Thumbnail) {
            Ok(true) => {
                tracing::debug!(
                    id = %task.book_id.0.to_hex(),
                    source_revision = ?revision,
                    "thumbnail terminal failure cached"
                );
            }
            Ok(false) => {}
            Err(error) => {
                tracing::debug!(
                    id = %task.book_id.0.to_hex(),
                    source_revision = ?revision,
                    error = %error,
                    "thumbnail failure cache save failed"
                );
            }
        }
    }
}

fn clear_thumbnail_failure(shared: &WorkerShared, task: &ThumbTask) {
    let _gate = shared.artifact_gate.read();
    if !shared.is_book_artifact_current(&task.book_id, task.book_artifact_generation)
        || !shared.is_thumbnail_current(&task.book_id, task.thumbnail_generation)
    {
        return;
    }
    let revision = SourceRevision::from_file_state(task.expected_size, task.expected_modified);
    if let Some(cache) = shared.artifact_failure_cache.as_ref() {
        match cache.clear_failure_for_revision(&task.book_id, &revision, ArtifactKind::Thumbnail) {
            Ok(true) => {
                tracing::debug!(
                    id = %task.book_id.0.to_hex(),
                    source_revision = ?revision,
                    "thumbnail failure cache cleared after success"
                );
            }
            Ok(false) => {}
            Err(error) => {
                tracing::debug!(
                    id = %task.book_id.0.to_hex(),
                    source_revision = ?revision,
                    error = %error,
                    "thumbnail failure cache clear failed"
                );
            }
        }
    }
}

pub(super) fn mark_thumbnail_failure_for_video(shared: &WorkerShared, task: &VideoThumbTask) {
    let _gate = shared.artifact_gate.read();
    if !shared.is_book_artifact_current(&task.book_id, task.book_artifact_generation)
        || !thumb_task_file_snapshot_matches_video(task)
    {
        return;
    }
    let revision = SourceRevision::from_file_state(task.expected_size, task.expected_modified);
    if let Some(cache) = shared.artifact_failure_cache.as_ref() {
        match cache.mark_failure_for_revision(&task.book_id, &revision, ArtifactKind::Thumbnail) {
            Ok(true) => tracing::debug!(
                id = %task.book_id.0.to_hex(),
                source_revision = ?revision,
                "video thumbnail failure cached"
            ),
            Ok(false) => {}
            Err(error) => tracing::debug!(
                id = %task.book_id.0.to_hex(),
                source_revision = ?revision,
                error = %error,
                "video thumbnail failure cache save failed"
            ),
        }
    }
}

pub(super) fn clear_thumbnail_failure_for_video(shared: &WorkerShared, task: &VideoThumbTask) {
    let _gate = shared.artifact_gate.read();
    if !shared.is_book_artifact_current(&task.book_id, task.book_artifact_generation) {
        return;
    }
    let revision = SourceRevision::from_file_state(task.expected_size, task.expected_modified);
    if let Some(cache) = shared.artifact_failure_cache.as_ref() {
        match cache.clear_failure_for_revision(&task.book_id, &revision, ArtifactKind::Thumbnail) {
            Ok(true) => tracing::debug!(
                id = %task.book_id.0.to_hex(),
                source_revision = ?revision,
                "video thumbnail failure cache cleared after success"
            ),
            Ok(false) => {}
            Err(error) => tracing::debug!(
                id = %task.book_id.0.to_hex(),
                source_revision = ?revision,
                error = %error,
                "video thumbnail failure cache clear failed"
            ),
        }
    }
}
