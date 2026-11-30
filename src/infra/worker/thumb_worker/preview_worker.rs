use super::*;

pub(super) fn preview_worker(
    control: Arc<PreviewControl>,
    tx: ThumbResultSender,
    animated_result: Arc<Mutex<Option<WorkerMsg>>>,
    repaint: RepaintNotifier,
) {
    let mut video_session: Option<VideoPreviewSession> = None;
    let mut animated_session: Option<AnimatedPreviewSession> = None;
    let mut static_session: Option<StaticPreviewSession> = None;
    let mut deferred_command: Option<PreviewCommand> = None;
    loop {
        let command = if let Some(deferred) = deferred_command.take() {
            // A command arriving after a frame boundary is newer than the
            // deferred command; keep the replaceable latest-command-wins
            // semantics even while a scrub decode is being resumed.
            control.take_pending().unwrap_or(deferred)
        } else {
            let wait = animated_session
                .as_ref()
                .and_then(|session| session.next_due)
                .map(|deadline| control.wait_until(deadline));
            match wait {
                Some(PreviewWait::Deadline) => {
                    if let Some(session) = animated_session.as_mut() {
                        decode_animated_preview_frame(session, &animated_result, &repaint)
                    }
                    continue;
                }
                Some(PreviewWait::Command(command)) => command,
                None => control.take(),
            }
        };

        match command {
            PreviewCommand::StartVideo { task, cancel_epoch } => {
                clear_animated_preview_result(&animated_result);
                animated_session = None;
                static_session = None;
                video_session = None;
                let cancelled = || control.cancel_epoch.load(Ordering::Acquire) != cancel_epoch;
                if cancelled() {
                    continue;
                }
                if !preview_task_file_snapshot_matches(&task) {
                    if !cancelled() {
                        send_video_preview_stale(&task, &tx, &repaint);
                    }
                    continue;
                }
                let decoder = match VideoFrameSource::open(
                    task.path.as_ref(),
                    task.target_width,
                    cancelled,
                ) {
                    Ok(decoder) => decoder,
                    Err(VideoFrameError::Cancelled) => continue,
                    Err(error) => {
                        if cancelled() {
                            continue;
                        }
                        let failure = VideoFailureDetail::from_error(&error);
                        tracing::debug!(
                            id = %task.book_id.0.to_hex(),
                            path = %task.path.display(),
                            failure = %failure.reason,
                            frames = ?failure.frames,
                            packets = ?failure.packets,
                            elapsed_ms = ?failure.elapsed.map(|value| value.as_millis()),
                            session_ended = true,
                            "video preview open failed"
                        );
                        if preview_task_file_snapshot_matches(&task) {
                            // Open failed before a decoder session existed. This request
                            // may be retried by a later fresh hover, never by VideoScene.
                            send_video_preview_failed(&task, true, &tx, &repaint);
                        } else {
                            send_video_preview_stale(&task, &tx, &repaint);
                        }
                        continue;
                    }
                };
                if cancelled() {
                    continue;
                }
                let Some(duration) = decoder.duration().filter(|duration| !duration.is_zero())
                else {
                    if preview_task_file_snapshot_matches(&task) {
                        let failure =
                            VideoFailureDetail::reason("video duration is unavailable or zero");
                        tracing::debug!(
                            id = %task.book_id.0.to_hex(),
                            path = %task.path.display(),
                            failure = %failure.reason,
                            session_ended = true,
                            "video preview open failed"
                        );
                        send_video_preview_failed(&task, true, &tx, &repaint);
                    } else {
                        send_video_preview_stale(&task, &tx, &repaint);
                    }
                    continue;
                };
                video_session = Some(VideoPreviewSession {
                    session_id: task.session_id,
                    book_id: task.book_id.clone(),
                    path: Arc::clone(&task.path),
                    target_width: task.target_width,
                    expected_size: task.expected_size,
                    expected_modified: task.expected_modified,
                    duration,
                    cancel_epoch,
                    decoder,
                });
                if let Some(current) = video_session.as_mut()
                    && decode_video_preview_scene(
                        current,
                        task.scene_percent,
                        &control,
                        &tx,
                        &repaint,
                    )
                {
                    video_session = None;
                }
            }
            PreviewCommand::StartAnimated(task) => {
                clear_animated_preview_result(&animated_result);
                video_session = None;
                static_session = None;
                animated_session = None;
                if let Some(mut current) =
                    open_animated_preview_session(task, &animated_result, &repaint)
                {
                    if current.task.scrub_bucket.is_some() {
                        decode_animated_preview_scrub(
                            &mut current,
                            &animated_result,
                            &repaint,
                            &control,
                            &mut deferred_command,
                        );
                    } else {
                        decode_animated_preview_frame(&mut current, &animated_result, &repaint);
                    }
                    animated_session = Some(current);
                }
            }
            PreviewCommand::AnimatedScrub(task) => {
                if animated_session
                    .as_ref()
                    .is_some_and(|current| animated_preview_session_matches(current, &task))
                {
                    let current = animated_session.as_mut().expect("animated session exists");
                    current.last_successful_scrub_bucket = clear_abandoned_scrub_guard(
                        current.task.scrub_bucket,
                        current.last_successful_scrub_bucket,
                        task.abandon_bucket_mask,
                    );
                    if should_skip_animated_scrub_command(
                        current.task.scrub_bucket,
                        current.last_successful_scrub_bucket,
                        task.scrub_bucket,
                    ) {
                        current.next_due = None;
                        continue;
                    }
                    current.task = task;
                    current.next_due = None;
                    decode_animated_preview_scrub(
                        current,
                        &animated_result,
                        &repaint,
                        &control,
                        &mut deferred_command,
                    );
                } else {
                    video_session = None;
                    static_session = None;
                    animated_session = None;
                    if let Some(mut current) =
                        open_animated_preview_session(task, &animated_result, &repaint)
                    {
                        current.next_due = None;
                        decode_animated_preview_scrub(
                            &mut current,
                            &animated_result,
                            &repaint,
                            &control,
                            &mut deferred_command,
                        );
                        animated_session = Some(current);
                    }
                }
            }
            PreviewCommand::AnimatedScrubAbandon {
                session_id,
                buckets,
            } => {
                let Some(current) = animated_session.as_mut() else {
                    continue;
                };
                if current.task.session_id != session_id {
                    continue;
                }
                let task = current.task.clone();
                let frame_index = current.next_frame_index;
                current.last_successful_scrub_bucket = clear_abandoned_scrub_guard(
                    current.task.scrub_bucket,
                    current.last_successful_scrub_bucket,
                    buckets,
                );
                send_animated_preview_abandoned(
                    &task,
                    buckets,
                    frame_index,
                    &animated_result,
                    &repaint,
                );
            }
            PreviewCommand::AnimatedAuto(task) => {
                if animated_session
                    .as_ref()
                    .is_some_and(|current| animated_preview_session_matches(current, &task))
                {
                    let current = animated_session.as_mut().expect("animated session exists");
                    current.task.scrub_bucket = None;
                    current.task.abandon_bucket_mask = 0;
                    current.last_successful_scrub_bucket = None;
                    current.next_due = Some(Instant::now());
                } else {
                    video_session = None;
                    static_session = None;
                    animated_session = None;
                    if let Some(mut current) =
                        open_animated_preview_session(task, &animated_result, &repaint)
                    {
                        decode_animated_preview_frame(&mut current, &animated_result, &repaint);
                        animated_session = Some(current);
                    }
                }
            }
            PreviewCommand::StartStatic(task) => {
                clear_animated_preview_result(&animated_result);
                video_session = None;
                animated_session = None;
                static_session = match open_static_preview_session(&task) {
                    Ok(session) => Some(session),
                    Err(stale) => {
                        send_static_preview_result(&task, stale, &animated_result, &repaint);
                        None
                    }
                };
                if let Some(current) = static_session.as_mut() {
                    decode_static_preview_page(current, &task, &animated_result, &repaint);
                }
            }
            PreviewCommand::VideoScene {
                session_id,
                scene_percent,
            } => {
                let Some(current) = video_session.as_mut() else {
                    continue;
                };
                if current.session_id != session_id {
                    continue;
                }
                let task = VideoPreviewTask {
                    session_id: current.session_id,
                    book_id: current.book_id.clone(),
                    path: Arc::clone(&current.path),
                    target_width: current.target_width,
                    expected_size: current.expected_size,
                    expected_modified: current.expected_modified,
                    scene_percent,
                };
                if !preview_task_file_snapshot_matches(&task) {
                    send_video_preview_stale(&task, &tx, &repaint);
                    video_session = None;
                    continue;
                }
                if decode_video_preview_scene(current, scene_percent, &control, &tx, &repaint) {
                    video_session = None;
                }
            }
            PreviewCommand::StaticPage(task) => {
                if !static_session
                    .as_ref()
                    .is_some_and(|session| static_preview_session_matches(session, &task))
                {
                    video_session = None;
                    animated_session = None;
                    static_session = match open_static_preview_session(&task) {
                        Ok(session) => Some(session),
                        Err(stale) => {
                            send_static_preview_result(&task, stale, &animated_result, &repaint);
                            None
                        }
                    };
                }
                if let Some(current) = static_session.as_mut() {
                    decode_static_preview_page(current, &task, &animated_result, &repaint);
                }
            }
            PreviewCommand::Stop => {
                clear_animated_preview_result(&animated_result);
                video_session = None;
                animated_session = None;
                static_session = None;
            }
            PreviewCommand::Shutdown => {
                clear_animated_preview_result(&animated_result);
                break;
            }
        }
    }
}
