use super::*;

type ThumbnailResult = (WorkerMsg, Option<DeferredCache>);
type AttachPageMapCacheHit<'a> =
    dyn Fn(ThumbnailResult, Option<PageMapStatus>) -> ThumbnailResult + 'a;

struct ThumbProcessingContext<'a> {
    shared: &'a WorkerShared,
    generation: &'a Arc<AtomicU64>,
    task_generation: u64,
    origin: RequestOrigin,
    source_revision: &'a SourceRevision,
    page_map_cache: Option<&'a Arc<PageMapDiskCache>>,
    page_map_cached: bool,
    page_map_failed: bool,
    page_map_cache_hit: Option<PageMapStatus>,
    is_folder_book: bool,
    is_zip_like: bool,
    is_epub: bool,
    attach_page_map_cache_hit: &'a AttachPageMapCacheHit<'a>,
}

pub(super) fn process_thumb(
    task: ThumbTask,
    shared: &WorkerShared,
    generation: &Arc<AtomicU64>,
    task_generation: u64,
    origin: RequestOrigin,
) -> (WorkerMsg, Option<DeferredCache>) {
    let id = &task.book_id;
    let source_revision =
        SourceRevision::from_file_state(task.expected_size, task.expected_modified);

    if !shared.is_thumbnail_current(id, task.thumbnail_generation) {
        return (WorkerMsg::Stale(task.book_id.clone()), None);
    }
    if !shared.is_book_artifact_current(id, task.book_artifact_generation) {
        return (WorkerMsg::Stale(task.book_id.clone()), None);
    }

    // 要求後に差し替わった古い結果は UI に返さない。
    if !thumb_task_file_snapshot_matches(&task) {
        let id_hex = id.0.to_hex();
        tracing::debug!(
            id = &id_hex[..8],
            path = %task.path.display(),
            "thumbnail task stale; file snapshot changed"
        );
        return (WorkerMsg::Stale(id.clone()), None);
    }
    let task_artifact_generation = shared.artifact_generation.load(Ordering::Relaxed);
    if generation.load(Ordering::Relaxed) != task_generation
        || task_artifact_generation != shared.artifact_generation.load(Ordering::Relaxed)
    {
        return (WorkerMsg::Stale(id.clone()), None);
    }

    shared.schedule_artifact_prune(
        id,
        Arc::clone(&task.path),
        source_revision.clone(),
        task_artifact_generation,
        task.book_artifact_generation,
    );

    let source_kind = book_source_kind(&task.path);
    let is_folder_book = matches!(source_kind, BookSourceKind::Folder);
    let is_zip_like = matches!(source_kind, BookSourceKind::Zip);
    let is_epub = matches!(source_kind, BookSourceKind::Epub);
    let is_page_map_supported_source = matches!(
        source_kind,
        BookSourceKind::Folder | BookSourceKind::Zip | BookSourceKind::Rar | BookSourceKind::Epub
    );
    let page_map_cache = if is_page_map_supported_source {
        shared.page_map_cache.as_ref()
    } else {
        None
    };
    let page_map_cached_page_count = if !task.bypass_cache {
        page_map_cache.and_then(|cache| cache.get_page_count_for_revision(id, &source_revision))
    } else {
        None
    };
    let page_map_cached = page_map_cached_page_count.is_some();
    let page_map_cache_hit = page_map_cached_page_count.map(|page_count| PageMapStatus {
        book_id: task.book_id.clone(),
        source_revision: source_revision.clone(),
        task_generation,
        task_artifact_generation: shared.artifact_generation.load(Ordering::Relaxed),
        task_book_artifact_generation: task.book_artifact_generation,
        failed: false,
        page_count: Some(page_count),
    });
    let task_for_page_map_cache_hit = task.clone();
    let attach_page_map_cache_hit =
        |result: (WorkerMsg, Option<DeferredCache>), status: Option<PageMapStatus>| {
            let (msg, deferred) = result;
            let deferred = match (deferred, status) {
                (Some(mut deferred), Some(status)) => {
                    deferred.page_map = Some(DeferredPageMap::Cached(status));
                    Some(deferred)
                }
                (None, Some(status)) => Some(DeferredCache {
                    generation: Arc::clone(generation),
                    artifact_generation: Arc::clone(&shared.artifact_generation),
                    book_artifact_generations: Arc::clone(&shared.book_artifact_generations),
                    artifact_gate: Arc::clone(&shared.artifact_gate),
                    page_map_coordinator: Arc::clone(&shared.page_map_coordinator),
                    task_generation,
                    task_artifact_generation: status.task_artifact_generation,
                    task_book_artifact_generation: status.task_book_artifact_generation,
                    disk_cache: Arc::clone(&shared.disk_cache),
                    id: task_for_page_map_cache_hit.book_id.clone(),
                    source_path: Arc::clone(&task_for_page_map_cache_hit.path),
                    file_size: task_for_page_map_cache_hit.expected_size,
                    modified: task_for_page_map_cache_hit.expected_modified,
                    thumb: None,
                    is_video_thumbnail: false,
                    page_map: Some(DeferredPageMap::Cached(status)),
                }),
                (deferred, None) => deferred,
            };
            (msg, deferred)
        };
    let page_map_failed = !task.bypass_cache
        && shared.artifact_failure_cache.as_ref().is_some_and(|cache| {
            cache.has_failure_for_revision(id, &source_revision, ArtifactKind::PageMap)
        });
    if page_map_failed {
        tracing::debug!(
            id = %id.0.to_hex(),
            path = %task.path.display(),
            source_revision = ?source_revision,
            "thumbnail request skips page-map generation by failure cache"
        );
    }

    let mut context = ThumbProcessingContext {
        shared,
        generation,
        task_generation,
        origin,
        source_revision: &source_revision,
        page_map_cache,
        page_map_cached,
        page_map_failed,
        page_map_cache_hit,
        is_folder_book,
        is_zip_like,
        is_epub,
        attach_page_map_cache_hit: &attach_page_map_cache_hit,
    };
    if let Some(result) = cached_thumbnail_result(&task, &mut context) {
        return result;
    }

    if is_folder_book || is_zip_like || is_epub {
        return process_source_specific_thumbnail(task, &mut context);
    }
    let resized =
        match decode_single_source_thumbnail(&task, matches!(source_kind, BookSourceKind::Rar)) {
            Ok(resized) => resized,
            Err(message) => return (*message, None),
        };
    let webp = img::encode_webp(&resized).ok();

    if context.generation.load(Ordering::Relaxed) != context.task_generation {
        return (WorkerMsg::Stale(id.clone()), None);
    }
    if !thumb_task_file_snapshot_matches(&task) {
        return (WorkerMsg::Stale(id.clone()), None);
    }

    // decode/resize 完了後は UI を先に返し、WebP 保存は DeferredCache に分離する。
    let msg = store_and_ready(
        resized,
        task.clone(),
        context.shared,
        context.origin.is_visible(),
        true,
    );
    let task_artifact_generation = context.shared.artifact_generation.load(Ordering::Relaxed);
    let deferred = DeferredCache {
        generation: Arc::clone(context.generation),
        artifact_generation: Arc::clone(&context.shared.artifact_generation),
        book_artifact_generations: Arc::clone(&context.shared.book_artifact_generations),
        artifact_gate: Arc::clone(&context.shared.artifact_gate),
        page_map_coordinator: Arc::clone(&context.shared.page_map_coordinator),
        task_generation: context.task_generation,
        task_artifact_generation,
        task_book_artifact_generation: task.book_artifact_generation,
        disk_cache: Arc::clone(&context.shared.disk_cache),
        id: task.book_id.clone(),
        source_path: Arc::clone(&task.path),
        file_size: task.expected_size,
        modified: task.expected_modified,
        thumb: webp.map(DeferredThumbWrite::new),
        is_video_thumbnail: false,
        page_map: if !context.page_map_cached && !context.page_map_failed {
            context.page_map_cache.and_then(|cache| {
                let request = build_page_map_complete_request(
                    &task,
                    context.source_revision,
                    context.shared,
                    context.task_generation,
                    Arc::clone(cache),
                );
                if context
                    .shared
                    .page_map_coordinator
                    .reserve_page_map_complete_request(&request)
                {
                    Some(DeferredPageMap::Complete { request })
                } else {
                    None
                }
            })
        } else {
            None
        },
    };
    (context.attach_page_map_cache_hit)((msg, Some(deferred)), context.page_map_cache_hit.take())
}

fn cached_thumbnail_result(
    task: &ThumbTask,
    context: &mut ThumbProcessingContext<'_>,
) -> Option<(WorkerMsg, Option<DeferredCache>)> {
    let id = &task.book_id;
    let memory_thumb = if !task.bypass_cache {
        let _gate = context.shared.artifact_gate.read();
        context.shared.mem_cache.get(id, task.target_width)
    } else {
        None
    };
    if let Some(thumb) = memory_thumb {
        if context.generation.load(Ordering::Relaxed) != context.task_generation {
            return Some((WorkerMsg::Stale(id.clone()), None));
        }
        let deferred = if !context.page_map_cached && !context.page_map_failed {
            context.page_map_cache.and_then(|cache| {
                page_map_cache_miss_deferred(
                    task,
                    context.source_revision,
                    context.shared,
                    context.generation,
                    context.task_generation,
                    Arc::clone(cache),
                )
            })
        } else {
            None
        };
        return Some((context.attach_page_map_cache_hit)(
            (
                WorkerMsg::Ready(ReadyThumb {
                    book_id: id.clone(),
                    book_artifact_generation: task.book_artifact_generation,
                    thumbnail_generation: task.thumbnail_generation,
                    pixels: thumb.pixels,
                    width: thumb.width,
                    height: thumb.height,
                    expected_size: task.expected_size,
                    expected_modified: task.expected_modified,
                    generated: false,
                }),
                deferred,
            ),
            context.page_map_cache_hit.take(),
        ));
    }

    let disk_thumb = if !task.bypass_cache {
        let _gate = context.shared.artifact_gate.read();
        context
            .shared
            .disk_cache
            .get_thumb(id, task.expected_size, task.expected_modified)
    } else {
        None
    };
    if let Some(webp_bytes) = disk_thumb {
        match img::decode_webp(&webp_bytes) {
            Ok(decoded) => {
                if context.generation.load(Ordering::Relaxed) != context.task_generation {
                    return Some((WorkerMsg::Stale(id.clone()), None));
                }
                let deferred = if !context.page_map_cached && !context.page_map_failed {
                    context.page_map_cache.and_then(|cache| {
                        page_map_cache_miss_deferred(
                            task,
                            context.source_revision,
                            context.shared,
                            context.generation,
                            context.task_generation,
                            Arc::clone(cache),
                        )
                    })
                } else {
                    None
                };
                return Some((context.attach_page_map_cache_hit)(
                    (
                        store_and_ready(
                            decoded,
                            task.clone(),
                            context.shared,
                            context.origin.is_visible(),
                            false,
                        ),
                        deferred,
                    ),
                    context.page_map_cache_hit.take(),
                ));
            }
            Err(_) => {
                let id_hex = id.0.to_hex();
                tracing::warn!(id = &id_hex[..8], "broken disk cache entry, re-generating");
            }
        }
    }

    if !task.bypass_cache
        && context
            .shared
            .artifact_failure_cache
            .as_ref()
            .is_some_and(|cache| {
                cache.has_failure_for_revision(id, context.source_revision, ArtifactKind::Thumbnail)
            })
    {
        tracing::debug!(
            id = %id.0.to_hex(),
            path = %task.path.display(),
            source_revision = ?context.source_revision,
            "thumbnail request skipped by failure cache"
        );
        return Some((WorkerMsg::FailedPermanent(id.clone()), None));
    }
    None
}

fn process_source_specific_thumbnail(
    task: ThumbTask,
    context: &mut ThumbProcessingContext<'_>,
) -> (WorkerMsg, Option<DeferredCache>) {
    if context.is_folder_book {
        if let Some(page_map_cache) = context
            .page_map_cache
            .filter(|_| !context.page_map_cached && !context.page_map_failed)
        {
            return (context.attach_page_map_cache_hit)(
                process_folder_book_artifacts(
                    task,
                    context.shared,
                    context.generation,
                    context.task_generation,
                    context.origin.is_visible(),
                    context.origin,
                    Arc::clone(page_map_cache),
                ),
                context.page_map_cache_hit.take(),
            );
        }
        return (context.attach_page_map_cache_hit)(
            process_folder_thumbnail_only(
                task,
                context.shared,
                context.generation,
                context.task_generation,
                context.origin.is_visible(),
                context.origin,
            ),
            context.page_map_cache_hit.take(),
        );
    }

    if context.is_zip_like {
        if let Some(page_map_cache) = context
            .page_map_cache
            .filter(|_| !context.page_map_cached && !context.page_map_failed)
        {
            return (context.attach_page_map_cache_hit)(
                process_zip_book_artifacts(
                    task,
                    context.shared,
                    context.generation,
                    context.task_generation,
                    context.origin.is_visible(),
                    context.origin,
                    Arc::clone(page_map_cache),
                ),
                context.page_map_cache_hit.take(),
            );
        }
        return (context.attach_page_map_cache_hit)(
            process_zip_thumbnail_only(
                task,
                context.shared,
                context.generation,
                context.task_generation,
                context.origin.is_visible(),
                context.origin,
            ),
            context.page_map_cache_hit.take(),
        );
    }

    if context.is_epub {
        if let Some(page_map_cache) = context
            .page_map_cache
            .filter(|_| !context.page_map_cached && !context.page_map_failed)
        {
            return (context.attach_page_map_cache_hit)(
                process_epub_book_artifacts(
                    task,
                    context.shared,
                    context.generation,
                    context.task_generation,
                    context.origin.is_visible(),
                    context.origin,
                    Arc::clone(page_map_cache),
                ),
                context.page_map_cache_hit.take(),
            );
        }
        return (context.attach_page_map_cache_hit)(
            process_epub_thumbnail_only(
                task,
                context.shared,
                context.generation,
                context.task_generation,
                context.origin.is_visible(),
                context.origin,
            ),
            context.page_map_cache_hit.take(),
        );
    }
    unreachable!("source-specific thumbnail handler received unsupported kind")
}
fn decode_single_source_thumbnail(
    task: &ThumbTask,
    is_rar: bool,
) -> Result<img::DecodedImage, Box<WorkerMsg>> {
    let id = &task.book_id;
    let resized = if is_rar {
        let decoded = open_book_reader_for_thumb_worker(&task.path).and_then(|reader| {
            decode_book_cover_thumbnail(
                reader.as_ref(),
                task.cover_setting,
                task.target_width as u32,
            )
        });
        match decoded {
            Ok(decoded) => decoded,
            Err(e) => {
                let msg = failed_thumb_msg(id.clone(), &task.path, &e);
                if matches!(msg, WorkerMsg::FailedPermanent(_)) {
                    tracing::info!(path = %task.path.display(), "rar cover thumbnail: {e:#}");
                } else {
                    tracing::warn!(path = %task.path.display(), "rar cover thumbnail: {e:#}");
                }
                return Err(Box::new(msg));
            }
        }
    } else {
        let raw = match read_thumb_source_bytes(&task.path) {
            Ok(raw) => raw,
            Err(e) => {
                let msg = failed_thumb_msg(id.clone(), &task.path, &e);
                if matches!(msg, WorkerMsg::FailedPermanent(_)) {
                    tracing::info!(path = %task.path.display(), "thumb source read: {e:#}");
                } else {
                    tracing::warn!(path = %task.path.display(), "thumb source read: {e:#}");
                }
                return Err(Box::new(msg));
            }
        };

        if raw.len() > MAX_THUMB_RAW_BYTES {
            tracing::info!(
                path    = %task.path.display(),
                raw_mb  = raw.len() / 1_048_576,
                "thumbnail raw image too large, skipping"
            );
            return Err(Box::new(WorkerMsg::Failed(id.clone())));
        }

        let decoded =
            match img::decode_for_thumb(&raw, ImageFormatHint::Unknown, task.target_width as u32) {
                Ok(d) => d,
                Err(e) => {
                    let msg = failed_thumb_msg_for_image_decode(id.clone(), &raw, &e);
                    if matches!(msg, WorkerMsg::FailedPermanent(_)) {
                        tracing::info!(path = %task.path.display(), "decode: {e:#}");
                    } else {
                        tracing::warn!(path = %task.path.display(), "decode: {e:#}");
                    }
                    return Err(Box::new(msg));
                }
            };

        match img::resize_to_width(decoded, task.target_width as u32) {
            Ok(resized) => resized,
            Err(e) => {
                let msg = failed_thumb_msg(id.clone(), &task.path, &e);
                if matches!(msg, WorkerMsg::FailedPermanent(_)) {
                    tracing::info!(path = %task.path.display(), "resize: {e:#}");
                } else {
                    tracing::warn!(path = %task.path.display(), "resize: {e:#}");
                }
                return Err(Box::new(msg));
            }
        }
    };
    Ok(resized)
}
